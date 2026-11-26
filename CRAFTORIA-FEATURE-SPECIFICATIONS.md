# CRAFTORIA — COMPLETE FEATURE SPECIFICATIONS & ACCEPTANCE CRITERIA

## 1. Document Metadata

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria Complete Feature Specifications & Acceptance Criteria |
| **Version / Status** | Draft v0.1 — Requirements & QA Specification |
| **Date** | 26 November 2026 |
| **Source Documents** | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md), [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md) |
| **Scope** | 111 Agent Features (`A1`–`M9`) + 42 World Features (`W1`–`W42`) = 153 Total Features |

---

## 2. Purpose & Scope

This document defines the complete functional requirements, inputs, outputs, workflows, component interactions, data requirements, security boundaries, error handling, dependencies, constraints, testable acceptance criteria, verification methods, and open decisions for all **153 Craftoria features** (**111 Agent Features** and **42 World Features**).

It is intended for use by software architects, Rust/TypeScript developers, QA engineers, and AI agents implementing or verifying Craftoria. No application code is implemented here; this is strictly a requirements engineering and quality assurance specification.

---

## 3. Craftoria Product Context

Craftoria is an **AI Agent Platform** that presents agent activity through an interactive, cozy top-down 2D pixel-art world.

- **Four Domains:**
  1. **Agent:** AI runtime, reasoning, tools, memory, automation, multi-agent orchestration, and integrations.
  2. **World:** Interactive 2D pixel-art Hybrid Open World and simulation layer.
  3. **Progression:** Optional player XP, levels, quests, achievements, and world unlocks.
  4. **Presentation:** World View, Quick Control Popup, and Control Dashboard (Svelte 5 + TypeScript + PixiJS).
- **Non-Negotiable Principles:**
  - Agent-first, world-powered; backend execution is the single source of truth.
  - World activities reflect backend events; world animations never determine task success.
  - Agent execution continues when the user leaves World View.
  - World progression never gates core agent capabilities; Player XP is separate from agent execution progress.
  - Character HP and Mana are separate from model tokens and Compute Budget; survival mechanics never interrupt agent execution.
  - Control Dashboard is accessible independently of World View.
  - Supports beginners and advanced users, local and self-hosted cloud deployment (Docker Compose), and single-user/private operation (no multiplayer or PvP).
- **Technology Direction:** Rust modular monolith (Tokio, Axum, Reqwest, Serde, SQLx/SQLite, `tracing`, Clap, TOML/Figment), Svelte 5 + TypeScript + PixiJS frontend, Docker Compose deployment.

---

## 4. Source Documents & Authority

Precedence when interpreting requirements:
1. Explicitly confirmed Craftoria product decisions.
2. Official feature names and definitions in [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md).
3. Existing technical and architectural decisions in [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md).
4. Clearly labeled engineering proposals (`PROPOSED`).
5. Unresolved items (`OPEN DECISION`).

---

## 5. Specification Methodology

Every feature contains all 16 standardized sections (`1. Overview` through `16. Open Decisions`). Unconfirmed numeric thresholds (timeouts, file size caps, token limits, FPS/RAM budgets, retention periods) are explicitly marked `OPEN DECISION — Target value requires confirmation.` rather than invented as false precision; provisional recommendations are marked `PROPOSED`.

---

## 6. Requirement ID Convention

- **Feature IDs:** Match [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md) (`A1`–`A10`, `B1`–`B6`, `C1`–`C6`, `D1`–`D11`, `E1`–`E9`, `F1`–`F9`, `G1`–`G8`, `H1`–`H10`, `I1`–`I10`, `J1`–`J7`, `K1`–`K9`, `L1`–`L7`, `M1`–`M9`, `W1`–`W42`).
- **Functional Requirements:** `FR-<FEATURE_ID>-<NNN>` (e.g., `FR-A1-001`, `FR-W1-001`).
- **Acceptance Criteria:** `AC-<FEATURE_ID>-<NNN>` (e.g., `AC-A1-001`, `AC-W1-001`), written in `Given / When / Then` format.

---

## 7. Agent Feature Specifications

### A. Agent Runtime & Intelligence

#### A1 — Autonomous Tool-Calling Loop

**1. Overview**
Core execution loop allowing an agent to reason, invoke tools, evaluate tool outputs, and iterate until task completion or human intervention.

**2. Objective**
Enables agents to complete multi-step real-world tasks autonomously instead of stopping after a single model response.

**3. User Stories**
- As a user, I want the agent to run multiple reasoning and tool-calling steps automatically, so that complex requests complete without manual step-by-step prompting.
- As the Agent Runtime, I want bounded loop execution with persistent state, so that interrupted or runaway loops can be recovered or halted safely.

**4. Functional Requirements**
- `FR-A1-001`: The runtime shall execute tasks through `CREATED` -> `PLANNING` -> `RUNNING` -> `COMPLETED`/`FAILED`, pausing at `AWAITING_APPROVAL`, `WAITING_FOR_INPUT`, or `PAUSED` as triggered.
- `FR-A1-002`: On each iteration, the runtime shall submit assembled context and permitted tool schemas to the selected provider, parse tool calls, validate permissions, execute tools, and append results.
- `FR-A1-003`: The runtime shall enforce a bounded maximum iteration limit and Compute Budget (`W42`) check per run.

**5. Inputs**
User task prompt, active session (`A9`), context (`A4`), permitted tool schemas (`D1`, `D9`), provider configuration (`A6`), and Compute Budget (`W42`).

**6. Outputs**
Persisted `tasks` and `task_events` updates (`K7`), `task.progress` / `task.completed` / `task.failed` events, final assistant response (`A10`), and linked artifacts (`G5`).

**7. Expected Workflow**
1. User or scheduler submits a task.
2. Runtime creates `tasks` record (`CREATED` -> `PLANNING`).
3. Runtime enters `RUNNING` loop: calls `A6` Provider Router -> receives model response -> if tool calls exist, routes through `A3` Tool Calling; if approval needed, pauses in `AWAITING_APPROVAL`; if clarification needed, pauses in `WAITING_FOR_INPUT`.
4. Loop terminates on final answer (`COMPLETED`), unrecoverable error (`FAILED`), or user cancellation (`M4`).
5. On completion, emits `Task Completion` event for Artifact Storage and optional Progression reward.

**8. System Components & Interactions**
Agent Runtime, Provider Router (`A6`), Tool Registry (`D1`), Security Layer (`I1`–`I3`), Database (`K7`), Event System (`Section 5.4`), World Event Adapter (`PROPOSED` visual mapping).

**9. Data Requirements**
`tasks` (task_id, session_id, agent_id, status, iteration_count, error_info, timestamps) and `task_events` (event_id, task_id, event_type, payload, timestamp); owned by Agent Domain; persisted in SQLite.

**10. Permissions & Security**
Only authenticated user/authorized triggers (`I8`, `I9`) may start tasks; every tool call inside the loop is gated by `I1`–`I3`; high autonomy must never bypass `I3`.

**11. Error Handling & Edge Cases**
- Provider timeout/rate limit: delegate to `F8` (Retry) and `A7` (Fallback).
- Max iterations or budget reached: transition to `FAILED` or `PAUSED` with diagnostic message; never report `COMPLETED`.
- Process crash/restart: recover via `K6` from last persisted `task_events`.

**12. Dependencies**
Hard: `A2`, `A3`, `A4`, `A6`, `D1`, `D9`, `I3`, `K7`. Optional: `A7`, `A8`, `E1`, `W38`.

**13. Constraints & Limitations**
Must run in Tokio backend independently of World View; bounded by `W42` and iteration limits (`OPEN DECISION — Target value requires confirmation.`).

**14. Acceptance Criteria**
- `AC-A1-001`: Given a valid task and permitted tools, when the agent requires two sequential tool calls to answer, then the runtime executes both tool calls in order, persists step events, and marks the task `COMPLETED`.
- `AC-A1-002`: Given a task reaching the maximum iteration limit without finishing, when the limit is hit, then the runtime halts the loop and marks the task `FAILED` (not `COMPLETED`).
- `AC-A1-003`: Given a running task when World View is closed, when the loop continues executing, then the task completes in the backend and persists its final state.

**15. Verification Method**
Integration Test (`AC-A1-001`, `AC-A1-002`), End-to-End Test (`AC-A1-003`).

**16. Open Decisions**
- `CONFIRMED`: Backend is authoritative source of truth; World View is non-blocking.
- `OPEN DECISION`: Default max iteration limit per task (`PROPOSED`: configurable per agent role).

---

#### A2 — Multi-Step Reasoning

**1. Overview**
Capability to decompose complex requests into ordered sub-steps, track dependencies, and adapt plans as tool outputs arrive.

**2. Objective**
Prevents incomplete or out-of-order execution on multi-part tasks.

**3. User Stories**
- As a user, I want the agent to plan steps before acting on complex tasks, so that prerequisites are satisfied before dependent actions run.

**4. Functional Requirements**
- `FR-A2-001`: During `PLANNING`, the runtime shall allow the agent to produce a structured step plan before or alongside `RUNNING` execution.
- `FR-A2-002`: The runtime shall track step completion/failure and allow plan revision when tool results invalidate prior assumptions.

**5. Inputs**
User objective, `A4` context, `M2` goal context (if linked), and prior tool outputs.

**6. Outputs**
Structured plan steps persisted in `task_events` and surfaced to `K9` (Debugging UI) / `W39` (if mapped).

**7. Expected Workflow**
1. Task enters `PLANNING`.
2. Agent generates ordered steps and dependencies.
3. Runtime persists plan and transitions to `RUNNING`.
4. As steps execute via `A1` or `E1`, plan state updates until all steps finish or fail.

**8. System Components & Interactions**
Agent Runtime, Multi-Agent Orchestrator (`E1`), Database (`K7`), Presentation Layer (`K9`).

**9. Data Requirements**
Plan step list (step_id, description, status, dependencies) stored within `tasks`/`task_events`; owned by Agent Domain.

**10. Permissions & Security**
Planning cannot grant new tool permissions; plan steps containing untrusted data remain subject to `I10`.

**11. Error Handling & Edge Cases**
- Blocked/failed step: agent re-plans or transitions task to `FAILED`/`WAITING_FOR_INPUT`.

**12. Dependencies**
Hard: `A1`, `A4`, `K7`. Optional: `E1`, `M2`.

**13. Constraints & Limitations**
Plan reasoning quality depends on selected model capability (`A6`).

**14. Acceptance Criteria**
- `AC-A2-001`: Given a multi-part request with a dependency between step 1 and step 2, when the agent enters `PLANNING`, then a structured ordered plan is persisted in `task_events` before step 2 executes.
- `AC-A2-002`: Given a plan where step 1 fails, when the runtime processes the failure, then step 2 does not report false completion and the task either re-plans or transitions to `FAILED`.

**15. Verification Method**
Integration Test (`AC-A2-001`, `AC-A2-002`).

**16. Open Decisions**
- `PROPOSED`: Expose structured plan checklist in Dashboard task view.

---

#### A3 — Tool Calling

**1. Overview**
Runtime mechanism that validates, authorizes, executes, and records structured tool invocations requested by an AI model.

**2. Objective**
Safely translates model tool-call outputs into real backend operations.

**3. User Stories**
- As an agent, I want to invoke registered tools with structured arguments, so that I can inspect files, run commands, or call integrations.

**4. Functional Requirements**
- `FR-A3-001`: The runtime shall validate every model tool-call payload against the tool's registered JSON schema (`D1`, `M7`).
- `FR-A3-002`: Before execution, the runtime shall check `D9` (Tool Permissions), `I2` (Allow/Deny Lists), and `I3` (Approval System).
- `FR-A3-003`: The runtime shall record every invocation attempt and result/error in `D11` (Execution Logs).

**5. Inputs**
Model tool-call request (tool_name, arguments), active agent permission profile (`I1`), and `D1` schema.

**6. Outputs**
Structured tool result/error returned to `A1`, `tool_executions` log (`D11`), and audit log (`I7`) if denied/high-risk.

**7. Expected Workflow**
1. Model emits tool call.
2. Runtime resolves tool in `D1`.
3. Validates arguments against schema.
4. Evaluates `D9`/`I2` and `I3` approval if required.
5. Executes tool handler, logs to `D11`, and returns output to `A1`.

**8. System Components & Interactions**
Agent Runtime, Tool Registry (`D1`), Security Layer (`I1`–`I3`, `I6`), Database (`D11`).

**9. Data Requirements**
`tool_executions` (execution_id, task_id, tool_name, redacted_args, status, redacted_output, duration_ms, timestamp); owned by Agent/Tool subsystem.

**10. Permissions & Security**
Default deny (`Section 6.1`); high-risk tools require `I3` approval; `Prohibited` tools are always rejected; secrets redacted (`I4`).

**11. Error Handling & Edge Cases**
- Unknown tool or invalid arguments: return structured validation error to model without executing.
- Tool timeout/crash: enforce timeout, log error (`K3`), return failure to `A1`.

**12. Dependencies**
Hard: `D1`, `D9`, `D11`, `I2`, `I3`, `M7`.

**13. Constraints & Limitations**
Providers without native tool-calling support require adapter handling or capability routing (`A6`, `L2`).

**14. Acceptance Criteria**
- `AC-A3-001`: Given an agent with permission to invoke a registered tool, when it submits valid arguments, then the runtime validates the arguments, executes the tool, logs to `tool_executions`, and returns the result.
- `AC-A3-002`: Given an agent without permission to invoke a tool, when it submits a tool call, then the runtime rejects execution and records a security/denial event.
- `AC-A3-003`: Given invalid tool arguments against the registered schema, when invoked, then the runtime rejects the call before execution and returns a structured validation error.

**15. Verification Method**
Unit Test (`AC-A3-003`), Integration Test (`AC-A3-001`), Security Test (`AC-A3-002`).

**16. Open Decisions**
- `CONFIRMED`: Default-deny tool policy and explicit approval for high-risk actions.

---

#### A4 — Context Management

**1. Overview**
Assembles and budgets prompt context (system instructions, history, task state, memories, skills, file references) per model turn.

**2. Objective**
Ensures the model has accurate, relevant context within its token window without cross-session or cross-workspace leakage.

**3. User Stories**
- As the Agent Runtime, I want context assembled within the target model's token budget, so that model calls succeed reliably without dropping critical rules.

**4. Functional Requirements**
- `FR-A4-001`: The runtime shall assemble context strictly scoped to the active `session_id`, `agent_id`, and `workspace_id`.
- `FR-A4-002`: The runtime shall enforce token budgeting against the target model's context window and trigger `A5` (Context Compaction) when thresholds are exceeded.
- `FR-A4-003`: Untrusted external content (`D5`, `D6`, `D7`, `J7`) shall be delimited/tagged per `I10` before prompt injection.

**5. Inputs**
`A10` history, `B1`–`B4` memories, `C2` loaded skills, `G6` file references, `A1` active tool results, model context limit.

**6. Outputs**
Ordered, token-budgeted prompt payload for `L2` Provider Adapter.

**7. Expected Workflow**
1. Turn begins in `A1`.
2. Context manager gathers scoped system prompt, memories (`B5`), active skills (`C2`), file refs (`G6`), and recent history (`A10`).
3. Checks token count; triggers `A5` if over threshold.
4. Redacts secrets (`I4`) and tags untrusted segments (`I10`).
5. Dispatches payload to `A6`/`L2`.

**8. System Components & Interactions**
Agent Runtime, Memory System (`B1`–`B6`), Skills (`C2`–`C3`), Workspace (`G6`), Security (`I4`, `I10`).

**9. Data Requirements**
Transient assembled prompt + token count metadata; reads persisted `messages`, `memories`, `skills`.

**10. Permissions & Security**
Enforces `B6` memory isolation, `I6` workspace isolation, `I4` secret exclusion, and `I10` untrusted content isolation.

**11. Error Handling & Edge Cases**
- Single oversized tool output or file ref: truncate/chunk with clear indicator rather than crashing provider call.

**12. Dependencies**
Hard: `A5`, `A9`, `A10`, `B6`, `I4`, `I10`. Optional: `C2`, `G6`.

**13. Constraints & Limitations**
Context budget varies by provider/model (`L2`).

**14. Acceptance Criteria**
- `AC-A4-001`: Given two sessions in different workspaces, when context is assembled for Session A, then no project memory (`B3`) or file context from Workspace B is included.
- `AC-A4-002`: Given an oversized prompt exceeding the model's context limit, when context assembly runs, then compaction (`A5`) or bounded truncation is triggered before calling the provider.

**15. Verification Method**
Integration Test (`AC-A4-001`, `AC-A4-002`).

**16. Open Decisions**
- `OPEN DECISION`: Exact token-counting strategy across heterogeneous providers (`PROPOSED`: provider tokenizer or conservative char-to-token fallback).

---

#### A5 — Context Compaction

**1. Overview**
Summarizes or compresses older conversation turns and tool outputs when approaching model context limits while preserving critical instructions and task state.

**2. Objective**
Prevents context-overflow failures (`Section 4.3`) in long-running sessions.

**3. User Stories**
- As a user, I want long agent sessions to continue smoothly without hitting context-length errors, so that multi-hour tasks do not stall.

**4. Functional Requirements**
- `FR-A5-001`: When context usage exceeds the compaction threshold, the runtime shall summarize older turns into a compact summary block while retaining system rules, active task state, and recent turns.
- `FR-A5-002`: Compaction shall preserve original uncompacted messages in `A10` (Conversation History).

**5. Inputs**
Full session message list (`A10`), active task state (`K7`), and model context limit.

**6. Outputs**
Compact summary block stored in `B4` / `sessions` metadata and updated prompt context (`A4`).

**7. Expected Workflow**
1. `A4` detects token count >= threshold.
2. Compactor selects older turns outside the protected recent window.
3. Generates summary preserving decisions, constraints, and unresolved items.
4. Stores summary reference and supplies compacted context to `A4`.

**8. System Components & Interactions**
Agent Runtime, Context Management (`A4`), Session Memory (`B4`), Conversation History (`A10`), Provider Router (`A6`).

**9. Data Requirements**
Compaction summary record linked to `session_id` and message range; original `messages` remain immutable in SQLite.

**10. Permissions & Security**
Compacted summaries must never drop active permission constraints or unredacted secrets (`I4`).

**11. Error Handling & Edge Cases**
- Compaction model call fails: fall back to deterministic sliding-window truncation of oldest non-critical tool outputs (`PROPOSED`).

**12. Dependencies**
Hard: `A4`, `A10`. Optional: `B4`, `A6`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for exact compaction trigger threshold (e.g., 80% of context window).

**14. Acceptance Criteria**
- `AC-A5-001`: Given a session exceeding the compaction threshold, when the next turn is prepared, then older turns are compacted into a summary while preserving active task state and keeping raw messages intact in `A10`.

**15. Verification Method**
Integration Test (`AC-A5-001`).

**16. Open Decisions**
- `OPEN DECISION`: Exact compaction trigger percentage and protected recent-turn count (`PROPOSED`: configurable).

---

#### A6 — Provider Router

**1. Overview**
Routing layer that selects an eligible AI provider and model based on configuration, capability requirements, availability, and cost policies.

**2. Objective**
Enables seamless switching across local (Ollama) and cloud (OpenAI, Anthropic, compatible, custom) providers.

**3. User Stories**
- As a user, I want Craftoria to route requests to my configured local or cloud model based on task needs, so that I am not locked into one AI vendor.

**4. Functional Requirements**
- `FR-A6-001`: The router shall select a configured, enabled provider/model (`providers`, `models`) matching required capabilities (streaming, tool calling, vision, audio).
- `FR-A6-002`: If no provider is configured or reachable, the router shall return a clear unavailability error without crashing the application (`Section 1.2 #10`).

**5. Inputs**
Request capability requirements, agent/session model preference, `L5` configuration, provider health status (`K8`).

**6. Outputs**
Selected `(provider_id, model_id)` adapter handle (`L2`) or structured routing error.

**7. Expected Workflow**
1. Runtime requests a model for a turn with capability flags.
2. Router filters enabled `models` by required capabilities.
3. Applies user/agent priority or cost/availability policy.
4. Returns selected `L2` adapter or triggers `A7` (Fallback) if unavailable.

**8. System Components & Interactions**
Provider Router, Provider Adapters (`L2`), Configuration (`L5`), Health Checks (`K8`), Token & Cost Tracking (`K5`).

**9. Data Requirements**
`providers` (provider_id, type, base_url, enabled) and `models` (model_id, provider_id, capabilities, context_window, pricing); owned by Agent/Config subsystem.

**10. Permissions & Security**
API keys retrieved strictly via `I4` (Secret Management) at adapter invocation time.

**11. Error Handling & Edge Cases**
- No capable model available: return explicit capability mismatch error to caller/UI.
- No provider configured: Craftoria remains open and operable offline (`Section 1.2 #10`).

**12. Dependencies**
Hard: `L2`, `L5`, `I4`. Optional: `A7`, `K5`, `K8`.

**13. Constraints & Limitations**
Cannot assume identical capabilities across providers.

**14. Acceptance Criteria**
- `AC-A6-001`: Given a task requiring vision (`J2`) and two configured models (one text-only, one vision-capable), when the router selects a model, then it selects the vision-capable model.
- `AC-A6-002`: Given no configured or reachable AI providers, when Craftoria starts, then the application opens cleanly and reports provider unavailability on chat/task submission without crashing.

**15. Verification Method**
Unit Test (`AC-A6-001`), Integration Test (`AC-A6-002`).

**16. Open Decisions**
- `OPEN DECISION`: Final beginner vs. advanced UX for provider/model routing configuration (`Section 15`).

---

#### A7 — Model Fallback

**1. Overview**
Automatic failover to an eligible secondary model/provider when the primary model fails due to timeout, rate limit, or outage.

**2. Objective**
Increases task completion reliability despite external AI provider instability.

**3. User Stories**
- As a user, I want tasks to fall back to a backup model if my primary provider times out or hits rate limits, so that background tasks still complete.

**4. Functional Requirements**
- `FR-A7-001`: On retryable provider errors (`timeout`, `429`, `5xx`), after bounded `F8` retries, the runtime shall switch to the next eligible fallback model matching required capabilities.
- `FR-A7-002`: The runtime shall record every fallback event in `task_events` and `K2` (Structured Logs).

**5. Inputs**
Primary provider failure classification, fallback chain configuration (`L5`), required task capabilities.

**6. Outputs**
Fallback invocation result or final `FAILED` error if all fallbacks fail.

**7. Expected Workflow**
1. Primary provider call fails with retryable error.
2. `F8` retry policy executes or exhausts attempts.
3. `A7` checks configured fallback list for capability-compatible model.
4. Re-dispatches request via `A6`/`L2` and logs switch.

**8. System Components & Interactions**
Provider Router (`A6`), Provider Adapters (`L2`), Retry Mechanism (`F8`), Error Tracking (`K3`), Token & Cost Tracking (`K5`).

**9. Data Requirements**
Fallback chain config (`L5`) and fallback event records in `task_events`.

**10. Permissions & Security**
Fallback must not route sensitive workspace data to an unapproved external provider if restricted by user policy (`PROPOSED`).

**11. Error Handling & Edge Cases**
- All fallbacks exhausted: mark task `FAILED` with aggregated error details (`K3`).

**12. Dependencies**
Hard: `A6`, `L2`, `F8`. Optional: `K3`, `K5`.

**13. Constraints & Limitations**
Must enforce bounded fallback chain length (`OPEN DECISION — Target value requires confirmation.`).

**14. Acceptance Criteria**
- `AC-A7-001`: Given a primary provider returning a timeout/rate-limit error and a configured capability-compatible fallback model, when the request fails over, then the fallback model completes the request and the switch is logged.
- `AC-A7-002`: Given all primary and fallback providers failing, when the chain is exhausted, then the task transitions to `FAILED` and records the errors.

**15. Verification Method**
Integration Test (`AC-A7-001`, `AC-A7-002`).

**16. Open Decisions**
- `OPEN DECISION`: Default max fallback hops (`PROPOSED`: configurable ordered list).

---

#### A8 — Response Streaming

**1. Overview**
Progressive token-by-token and status delivery from AI providers through the Axum WebSocket gateway to clients.

**2. Objective**
Provides immediate visual feedback and enables early `M4` (Session Steering) during long responses.

**3. User Stories**
- As a user, I want to see agent responses stream in real time, so that I do not have to wait blindly for long outputs.

**4. Functional Requirements**
- `FR-A8-001`: When the selected provider supports streaming, the backend shall forward incremental text/tool-call deltas over `H4` (WebSocket) as they arrive.
- `FR-A8-002`: The backend shall persist the complete assembled message to `A10` upon stream completion or partial interruption.

**5. Inputs**
Provider SSE/stream chunks (`L2`), active `session_id` / `task_id`.

**6. Outputs**
WebSocket stream delta events (`H4`), updated `H2` (Chat UI), and final persisted `messages` row (`A10`).

**7. Expected Workflow**
1. `L2` opens streaming HTTP request via `Reqwest`.
2. Backend parses stream chunks, emits `H4` WebSocket delta events.
3. On stream end, commits full message to SQLite (`A10`) and `K5` token count.

**8. System Components & Interactions**
Provider Adapters (`L2`), WebSocket Gateway (`H4`), Chat Interface (`H2`), Database (`A10`).

**9. Data Requirements**
Transient stream buffer; final `messages` record persisted in SQLite.

**10. Permissions & Security**
Stream events are sent only to authenticated WebSocket sessions (`H4`, `I8`).

**11. Error Handling & Edge Cases**
- Client disconnects mid-stream: backend continues receiving/persisting the response (`F3`); client fetches full message on reconnect.
- Provider lacks streaming: emit full response as a single completion event.

**12. Dependencies**
Hard: `L2`, `H4`, `A10`.

**13. Constraints & Limitations**
Requires WebSocket connection for live UI updates; falls back to polling/fetch if disconnected.

**14. Acceptance Criteria**
- `AC-A8-001`: Given a streaming-capable provider and an authenticated WebSocket client, when a response is generated, then incremental chunks arrive at the client before the full response finishes and the complete message is persisted in `A10`.

**15. Verification Method**
Integration Test (`AC-A8-001`), End-to-End Test (`AC-A8-001`).

**16. Open Decisions**
- `CONFIRMED`: WebSocket is the realtime transport (`Section 2.1`).

---

#### A9 — Session Management

**1. Overview**
Manages independent agent conversation/execution sessions (`sessions` entity), including lifecycle, workspace binding, and active agent/model settings.

**2. Objective**
Allows concurrent or sequential lines of work without mixing contexts.

**3. User Stories**
- As a user, I want to create, switch, pause, and archive independent sessions, so that each task or topic stays organized.

**4. Functional Requirements**
- `FR-A9-001`: The system shall support creating, listing, loading, updating, archiving, and deleting `sessions` in SQLite.
- `FR-A9-002`: Each session shall bind to an `agent_id`, optional `workspace_id` (`G1`), and isolated context (`A4`, `B4`).

**5. Inputs**
Session creation/update requests from `H1` (Web UI), `L4` (CLI), or `H9` (Multi-Channel Sessions).

**6. Outputs**
Persisted `sessions` records and session lifecycle events.

**7. Expected Workflow**
1. User/channel requests new or existing session.
2. Backend creates or loads `sessions` row from SQLite.
3. Routes incoming messages/tasks into that session's isolated context.

**8. System Components & Interactions**
Agent Runtime, Database (`sessions`), Workspace Manager (`G1`), Multi-Channel Sessions (`H9`), Presentation Layer (`H1`).

**9. Data Requirements**
`sessions` (session_id, title, agent_id, workspace_id, channel_bindings, status, created_at, updated_at); owned by Agent Domain.

**10. Permissions & Security**
Authenticated owner/devices only (`I8`, `H10`); deleting a session must handle active tasks cleanly.

**11. Error Handling & Edge Cases**
- Request for non-existent session: return `404` / structured not-found error.

**12. Dependencies**
Hard: `A10`, `E5`, `K7`. Optional: `G1`, `H9`.

**13. Constraints & Limitations**
Session state must survive backend restarts.

**14. Acceptance Criteria**
- `AC-A9-001`: Given two active sessions, when a user sends messages to Session 1 and restarts the backend, then Session 1 and Session 2 remain distinct and recoverable from SQLite.

**15. Verification Method**
Integration Test (`AC-A9-001`).

**16. Open Decisions**
- `CONFIRMED`: SQLite persists session state.

---

#### A10 — Conversation History

**1. Overview**
Persistent storage and retrieval of all user messages, assistant responses, tool summaries, and system events within sessions.

**2. Objective**
Preserves full interaction history for inspection, resumption, and offline review (`Section 1.2 #10`).

**3. User Stories**
- As a user, I want to browse and search past conversations even when offline from AI providers, so that I can review prior decisions and outputs.

**4. Functional Requirements**
- `FR-A10-001`: Every turn in a session shall be persisted in `messages` in SQLite with role, content, timestamp, and `task_id` reference.
- `FR-A10-002`: The API and UI shall support paginated retrieval of conversation history without requiring an active AI provider connection.

**5. Inputs**
User prompts, assistant responses (`A8`), tool execution summaries (`D11`), system notices.

**6. Outputs**
Persisted `messages` rows and paginated history API responses.

**7. Expected Workflow**
1. Message created by user or agent.
2. Redact secrets (`I4`) and commit to SQLite (`messages`).
3. Client queries history endpoint on session open/scroll.

**8. System Components & Interactions**
Database (`messages`), Security (`I4`), Chat Interface (`H2`), Data Export (`M8`).

**9. Data Requirements**
`messages` (message_id, session_id, task_id, role, content, metadata, created_at); owned by Agent Domain.

**10. Permissions & Security**
Secrets must be redacted (`I4`) prior to persistence/retrieval; authenticated access only (`I8`).

**11. Error Handling & Edge Cases**
- Database write failure: surface explicit persistence error; do not silently drop user messages.

**12. Dependencies**
Hard: `A9`, `I4`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for optional retention/archival limits.

**14. Acceptance Criteria**
- `AC-A10-001`: Given a completed conversation and no reachable AI provider, when the user opens the session in Web UI, then all previously stored messages load accurately from SQLite.

**15. Verification Method**
Integration Test (`AC-A10-001`).

**16. Open Decisions**
- `OPEN DECISION`: History retention/archival policy (`PROPOSED`: keep indefinitely until user deletes/exports).

---

### B. Memory System

#### B1 — Persistent Memory

**1. Overview**
Long-term, cross-session storage of distilled facts, preferences, and project knowledge in SQLite (`memories` entity).

**2. Objective**
Eliminates repetitive re-prompting across sessions and restarts.

**3. User Stories**
- As a user, I want agents to remember important facts across restarts, so that continuity is maintained over time.

**4. Functional Requirements**
- `FR-B1-001`: The Memory System shall persist validated memory records (`memories`) in SQLite across application restarts.
- `FR-B1-002`: Ordinary chat messages shall **not** automatically become permanent memory unless explicitly promoted by memory extraction rules or user action (`Part IV 4.2`).

**5. Inputs**
Explicit user memory commands, curated agent memory writes, scope metadata (`user`/`project`/`agent`).

**6. Outputs**
Persisted `memories` records and memory-updated events.

**7. Expected Workflow**
1. User or agent requests storing a memory with scope.
2. System validates content (secret scan `I4`, scope check `B6`).
3. Persists to SQLite `memories`.
4. Available to `B5` (Memory Search) across future sessions.

**8. System Components & Interactions**
Memory System, Database (`memories`), Context Management (`A4`), Security (`I4`, `I10`), Backup (`M9`).

**9. Data Requirements**
`memories` (memory_id, scope_type, scope_id, content, source_session_id, created_at, updated_at); owned by Agent/Memory subsystem.

**10. Permissions & Security**
Must redact/reject secrets (`I4`); untrusted external content (`I10`) must not be auto-saved as trusted instructions.

**11. Error Handling & Edge Cases**
- Duplicate/conflicting memory write: handled by `B6` curation/update rules.

**12. Dependencies**
Hard: `B6`, `I4`.

**13. Constraints & Limitations**
Bounded injection into `A4` context.

**14. Acceptance Criteria**
- `AC-B1-001`: Given a stored persistent memory, when the Craftoria backend restarts and a new session starts in the same scope, then the memory remains retrievable.

**15. Verification Method**
Integration Test (`AC-B1-001`).

**16. Open Decisions**
- `OPEN DECISION`: Automated vs. explicit-only memory extraction policy (`PROPOSED`: explicit + user-reviewable suggestions).

---

#### B2 — User Memory

**1. Overview**
Persistent memory scoped to the user's preferences, communication style, and recurring personal instructions.

**2. Objective**
Personalizes agent behavior consistently across all workspaces.

**3. User Stories**
- As a user, I want agents to remember my general preferences (e.g., preferred language or response format) across projects, so I do not repeat them.

**4. Functional Requirements**
- `FR-B2-001`: User Memory shall store `scope_type = user` records accessible across sessions when permitted by the agent profile.
- `FR-B2-002`: Project-specific rules (`B3`) or explicit security policies (`I1`–`I3`) shall take precedence over conflicting user style preferences.

**5. Inputs**
User preference updates from Chat, Dashboard, or Settings.

**6. Outputs**
`memories` entries with `scope_type = user` injected into `A4`.

**7. Expected Workflow**
1. User states or saves a personal preference.
2. Stored under `user` scope (`B1`).
3. Retrieved via `B5` for subsequent sessions.

**8. System Components & Interactions**
Memory System (`B1`, `B5`, `B6`), Context Management (`A4`), Control Dashboard (`H1`).

**9. Data Requirements**
`memories` rows with `scope_type = user`.

**10. Permissions & Security**
Single-user/private; isolated from untrusted external inputs (`I10`).

**11. Error Handling & Edge Cases**
- Contradictory preference: update/supersede via `B6`.

**12. Dependencies**
Hard: `B1`, `B5`, `B6`.

**13. Constraints & Limitations**
Must never override security policies (`I1`–`I3`).

**14. Acceptance Criteria**
- `AC-B2-001`: Given a saved User Memory preference, when the user starts a new session in a different workspace, then the preference is retrieved and available to `A4`.

**15. Verification Method**
Integration Test (`AC-B2-001`).

**16. Open Decisions**
- `CONFIRMED`: Single-user private scope.

---

#### B3 — Project Memory

**1. Overview**
Persistent memory scoped to a specific workspace (`G1`), storing architecture decisions, conventions, and domain facts.

**2. Objective**
Keeps project-specific knowledge accurate and isolated per codebase/workspace.

**3. User Stories**
- As a developer, I want each workspace to retain its own conventions and decisions, so that agents working in Project A never apply Project B's rules.

**4. Functional Requirements**
- `FR-B3-001`: Every Project Memory entry shall be bound to a specific `workspace_id` (`G1`).
- `FR-B3-002`: Project Memory shall be retrieved and injected **only** when the active session/task operates within that `workspace_id`.

**5. Inputs**
Workspace-scoped decisions/notes, `workspace_id` (`G1`).

**6. Outputs**
`memories` entries with `scope_type = project` and `scope_id = workspace_id`.

**7. Expected Workflow**
1. Agent or user records a project fact in Workspace A.
2. Persisted with `scope_id = workspace_A`.
3. `B5` queries only `workspace_A` memories when working in Workspace A.

**8. System Components & Interactions**
Memory System (`B1`, `B5`, `B6`), Workspace Manager (`G1`), Security (`I6`).

**9. Data Requirements**
`memories` rows keyed by `workspace_id`; deleted/archived cleanly if workspace is removed (`PROPOSED`).

**10. Permissions & Security**
Enforces `I6` (Workspace Isolation) and `B6` (Memory Isolation).

**11. Error Handling & Edge Cases**
- Session without workspace: skip project memory lookup cleanly.

**12. Dependencies**
Hard: `B1`, `B6`, `G1`, `I6`.

**13. Constraints & Limitations**
Zero cross-workspace leakage.

**14. Acceptance Criteria**
- `AC-B3-001`: Given Project Memory stored for Workspace A, when an agent runs a session in Workspace B, then Workspace A's project memory is not retrieved or injected.

**15. Verification Method**
Security Test (`AC-B3-001`), Integration Test (`AC-B3-001`).

**16. Open Decisions**
- `PROPOSED`: Cascade-delete or archive project memories when a workspace is deleted.

---

#### B4 — Session Memory

**1. Overview**
Temporary, session-scoped working memory holding intermediate notes and task state for the active session.

**2. Objective**
Supports multi-turn reasoning and `A5` compaction without polluting long-term user/project memory.

**3. User Stories**
- As an agent, I want to store temporary working notes during a session, so that I retain intermediate findings without cluttering permanent memory.

**4. Functional Requirements**
- `FR-B4-001`: Session Memory shall be scoped exclusively to `session_id` (`A9`).
- `FR-B4-002`: Session Memory shall not be promoted to `B2` or `B3` automatically without explicit promotion/curation (`B6`).

**5. Inputs**
Intermediate task notes, compaction summaries (`A5`), `session_id`.

**6. Outputs**
Session-scoped working notes available to `A4` during that session.

**7. Expected Workflow**
1. Agent writes working note to Session Memory.
2. `A4` includes relevant Session Memory in subsequent turns of the same session.
3. Archived/cleared when session is closed or deleted.

**8. System Components & Interactions**
Memory System, Session Management (`A9`), Context Management (`A4`), Context Compaction (`A5`).

**9. Data Requirements**
Session-scoped `memories` or session state records linked to `session_id`.

**10. Permissions & Security**
Strictly isolated per session (`B6`) and per subagent (`E3`).

**11. Error Handling & Edge Cases**
- Subagent crash: session memory remains intact up to last persisted write.

**12. Dependencies**
Hard: `A9`, `B6`.

**13. Constraints & Limitations**
Does not persist as global knowledge across unrelated sessions.

**14. Acceptance Criteria**
- `AC-B4-001`: Given a working note saved in Session 1's Session Memory, when Session 2 starts, then Session 1's Session Memory is not accessible in Session 2.

**15. Verification Method**
Integration Test (`AC-B4-001`).

**16. Open Decisions**
- `CONFIRMED`: Temporary session data must not auto-become permanent memory.

---

#### B5 — Memory Search

**1. Overview**
Scoped search and retrieval mechanism for querying relevant memories across `B1`–`B4`.

**2. Objective**
Injects only pertinent memories into context (`A4`) and lets users locate stored memories in the Dashboard.

**3. User Stories**
- As an agent, I want to search stored memories by relevance and scope, so that I recall needed context without overflowing the prompt.

**4. Functional Requirements**
- `FR-B5-001`: Memory Search shall filter all queries strictly by authorized scope (`user`, active `workspace_id`, active `session_id`, `agent_id`) before ranking results.
- `FR-B5-002`: Search shall return ranked matching records within a configurable result limit.

**5. Inputs**
Search query string/keywords, scope filter, max result count.

**6. Outputs**
Ranked list of matching `memories` records.

**7. Expected Workflow**
1. `A4` or Dashboard submits query + active scopes.
2. Backend executes scoped SQLite query (`PROPOSED`: FTS5 full-text search, optional vector search later).
3. Returns top-k results to caller.

**8. System Components & Interactions**
Memory System, Database (`memories`), Context Management (`A4`), Control Dashboard (`H1`).

**9. Data Requirements**
Indexed `memories` content and scope columns in SQLite.

**10. Permissions & Security**
Scope predicate is mandatory on every query (`B6`).

**11. Error Handling & Edge Cases**
- Empty query or no matches: return empty list cleanly.

**12. Dependencies**
Hard: `B1`, `B6`.

**13. Constraints & Limitations**
`OPEN DECISION`: Search ranking method for MVP (`PROPOSED`: SQLite FTS5 keyword/BM25 before adding embedding dependencies).

**14. Acceptance Criteria**
- `AC-B5-001`: Given memories in Workspace A and Workspace B matching the same keyword, when Memory Search runs in Workspace A, then only Workspace A (and permitted User) memories are returned.

**15. Verification Method**
Integration Test (`AC-B5-001`), Security Test (`AC-B5-001`).

**16. Open Decisions**
- `PROPOSED`: SQLite FTS5 for MVP search to avoid heavyweight vector DB dependencies (`Section 14 #10`).

---

#### B6 — Memory Curation, Update & Isolation

**1. Overview**
Lifecycle management (review, edit, deduplicate, expire, delete) and strict cross-context isolation for all memory scopes.

**2. Objective**
Prevents stale/contradictory memories and guarantees zero data leakage across users, projects, agents, or sessions.

**3. User Stories**
- As a user, I want to view, edit, and delete stored memories in the Dashboard, so that outdated or incorrect facts do not mislead future tasks.

**4. Functional Requirements**
- `FR-B6-001`: Users shall be able to list, inspect, update, and delete any memory record from the Control Dashboard.
- `FR-B6-002`: The Memory System shall enforce hard scope isolation on all reads and writes across projects (`B3`), agents (`E3`), and sessions (`B4`).

**5. Inputs**
User edit/delete/merge actions, agent memory update requests, scope predicates.

**6. Outputs**
Updated/deleted `memories` rows and audit/log entries.

**7. Expected Workflow**
1. User opens Memory view in Dashboard or agent updates an existing fact.
2. System validates scope ownership, updates/deletes record transactionally in SQLite.
3. Subsequent `B5` searches reflect the curated state immediately.

**8. System Components & Interactions**
Memory System, Control Dashboard (`H1`), Agent Isolation (`E3`), Workspace Isolation (`I6`).

**9. Data Requirements**
`memories` with `updated_at`, optional `expires_at` / `superseded_by` (`PROPOSED`).

**10. Permissions & Security**
Subagents cannot overwrite or delete parent/project memories unless explicitly permitted (`I1`).

**11. Error Handling & Edge Cases**
- Concurrent update: transactional SQLite update prevents partial corruption.

**12. Dependencies**
Hard: `B1`–`B5`, `E3`, `I6`.

**13. Constraints & Limitations**
Must preserve isolation invariants under all concurrent subagent runs (`E2`).

**14. Acceptance Criteria**
- `AC-B6-001`: Given an existing memory in the Dashboard, when the user edits or deletes it, then subsequent `B5` searches immediately return the updated content or exclude the deleted record.
- `AC-B6-002`: Given an isolated subagent (`E3`), when it attempts to read memories outside its granted scope, then the Memory System rejects or excludes those records.

**15. Verification Method**
Integration Test (`AC-B6-001`), Security Test (`AC-B6-002`).

**16. Open Decisions**
- `PROPOSED`: Automatic deduplication/conflict detection heuristics.

---

### C. Skills System

#### C1 — SKILL.md Standard

**1. Overview**
Standardized Markdown + YAML frontmatter specification (`SKILL.md`) defining skill identity, description, triggers, dependencies, required permissions, and instructions.

**2. Objective**
Provides a uniform, portable, human- and machine-readable contract for packaging reusable skills.

**3. User Stories**
- As a developer, I want skills defined in a consistent `SKILL.md` format, so that Craftoria can parse, validate, and load any skill predictably.

**4. Functional Requirements**
- `FR-C1-001`: The Skills System shall parse `SKILL.md` frontmatter (name, description, version, required_tools, requested_permissions) and instructional body.
- `FR-C1-002`: Malformed frontmatter or missing mandatory fields shall fail parsing cleanly (`C6`).

**5. Inputs**
`SKILL.md` file content and optional skill folder resources (`scripts/`, `references/`).

**6. Outputs**
Parsed skill metadata object stored/indexed in `skills` registry.

**7. Expected Workflow**
1. Skill directory is scanned or imported.
2. Parser reads `SKILL.md` frontmatter + body.
3. Hands parsed structure to `C6` (Skill Validation).

**8. System Components & Interactions**
Skills System, Database (`skills`), Validation (`C6`), Import/Export (`L6`).

**9. Data Requirements**
`skills` (skill_id, name, version, description, path, metadata_json, enabled, validation_status); owned by Agent/Skills subsystem.

**10. Permissions & Security**
Declared permissions in `SKILL.md` are **requests**, never auto-granted (`C6`, `I1`).

**11. Error Handling & Edge Cases**
- Missing `SKILL.md` or invalid YAML: mark skill `invalid` with line-level parse error.

**12. Dependencies**
Hard: `C6`.

**13. Constraints & Limitations**
Must support UTF-8 Markdown files.

**14. Acceptance Criteria**
- `AC-C1-001`: Given a valid `SKILL.md` with required frontmatter and body, when parsed by the Skills System, then all metadata fields and instructions are extracted into the `skills` registry.
- `AC-C1-002`: Given a `SKILL.md` missing required metadata fields, when parsed, then the parser rejects it with a structured validation error.

**15. Verification Method**
Unit Test (`AC-C1-001`, `AC-C1-002`).

**16. Open Decisions**
- `PROPOSED`: Exact YAML frontmatter schema fields for Craftoria `SKILL.md`.

---

#### C2 — Dynamic Loading

**1. Overview**
On-demand loading of full `SKILL.md` instructions and supporting files only when relevant to the active task.

**2. Objective**
Prevents prompt bloat and latency caused by loading all installed skills at startup.

**3. User Stories**
- As an agent, I want to load a skill's full instructions only when a task matches it, so that my context window stays focused.

**4. Functional Requirements**
- `FR-C2-001`: At session startup, the runtime shall load only lightweight metadata (`C3`), not full skill bodies.
- `FR-C2-002`: When a skill is selected via `C4` or user command, the runtime shall load the full `SKILL.md` body into `A4` (Context Management) for the active task/session.
- `FR-C2-003`: Loaded skills shall be unloadable when no longer needed or when the task finishes.

**5. Inputs**
Selected `skill_id`, active `session_id` / `task_id`, `skills` registry.

**6. Outputs**
Injected skill instructions in `A4` and `skill.loaded` trace event.

**7. Expected Workflow**
1. Agent or user selects a skill from `C4` / `C3` index.
2. Runtime verifies `enabled == true` and `validation_status == valid` (`C6`) and checks `I1` permissions.
3. Reads full `SKILL.md` into `A4` context.

**8. System Components & Interactions**
Skills System, Context Management (`A4`), Progressive Disclosure (`C3`), Security (`I1`).

**9. Data Requirements**
Active loaded skill set per session/task (transient or in `sessions`).

**10. Permissions & Security**
Cannot load disabled, unvalidated (`C6`), or unapproved (`I3`) skills.

**11. Error Handling & Edge Cases**
- Skill file missing on disk at load time: mark invalid and notify agent/user without crashing.

**12. Dependencies**
Hard: `C1`, `C3`, `C4`, `C6`, `A4`.

**13. Constraints & Limitations**
Subject to `A4` token budget.

**14. Acceptance Criteria**
- `AC-C2-001`: Given 10 installed skills, when a session starts, then none of the 10 full `SKILL.md` bodies are injected into `A4` until one is explicitly selected/triggered.
- `AC-C2-002`: Given an unvalidated or disabled skill, when dynamic loading is attempted, then the runtime refuses to load it.

**15. Verification Method**
Integration Test (`AC-C2-001`, `AC-C2-002`).

**16. Open Decisions**
- `CONFIRMED`: Dynamic on-demand loading rather than eager full-body loading.

---

#### C3 — Progressive Disclosure

**1. Overview**
Staged exposure of skill information: concise index (name + description) upfront, full `SKILL.md` on selection, and auxiliary references/scripts only when accessed.

**2. Objective**
Scales skill libraries cleanly within finite model context windows.

**3. User Stories**
- As the Agent Runtime, I want to expose only skill summaries initially and reveal details in stages, so that dozens of skills can be discoverable at minimal token cost.

**4. Functional Requirements**
- `FR-C3-001`: Initial context injection shall include only `skill_id`, `name`, and short `description` for enabled, valid skills.
- `FR-C3-002`: Full instructions and supporting `references/`/`scripts/` paths shall be exposed only upon skill activation (`C2`).

**5. Inputs**
Enabled valid skills in `skills` registry.

**6. Outputs**
Tiered context payloads (Tier 1: index; Tier 2: `SKILL.md`; Tier 3: supporting files).

**7. Expected Workflow**
1. `A4` requests available skill summary list.
2. `C3` formats Tier 1 index.
3. Agent activates skill -> Tier 2 (`C2`).
4. Agent reads specific reference file if needed -> Tier 3 (`D2` / `G6`).

**8. System Components & Interactions**
Skills System, Context Management (`A4`), Dynamic Loading (`C2`).

**9. Data Requirements**
Skill metadata fields in `skills`.

**10. Permissions & Security**
Tier 3 auxiliary file reads remain subject to skill path boundaries and `I1`/`D9`.

**11. Error Handling & Edge Cases**
- Missing auxiliary file: return clear file-not-found error.

**12. Dependencies**
Hard: `C1`, `C2`, `A4`.

**13. Constraints & Limitations**
Tier 1 index must remain concise (`PROPOSED`: max description length).

**14. Acceptance Criteria**
- `AC-C3-001`: Given an enabled skill with a 2,000-token `SKILL.md` and a 50-token description, when a new session initializes `A4`, then only the Tier 1 summary is present until the skill is activated.

**15. Verification Method**
Integration Test (`AC-C3-001`).

**16. Open Decisions**
- `PROPOSED`: Character/token cap on Tier 1 skill descriptions.

---

#### C4 — Skill Discovery

**1. Overview**
Search and matching mechanism allowing agents and users to find relevant skills by description, tags, capabilities, and task intent.

**2. Objective**
Ensures applicable skills are found accurately without manual memorization.

**3. User Stories**
- As a user, I want to search and filter installed skills in the Dashboard, so that I can assign or enable the right skill for my workflow.

**4. Functional Requirements**
- `FR-C4-001`: The system shall index skill names, descriptions, categories, and tags in `skills` for query/filter retrieval.
- `FR-C4-002`: Agents shall be able to query permitted, enabled, valid skills matching a task description.

**5. Inputs**
Search query/keywords, category/capability filters, agent permission profile (`I1`).

**6. Outputs**
Ranked list of matching Tier 1 skill summaries.

**7. Expected Workflow**
1. Agent or Dashboard submits discovery query.
2. Backend filters `skills` by `enabled`, `valid`, and `I1` compatibility.
3. Returns matching summaries.

**8. System Components & Interactions**
Skills System, Database (`skills`), Control Dashboard (`H1`), Agent Runtime (`A1`).

**9. Data Requirements**
Indexed `skills` metadata in SQLite.

**10. Permissions & Security**
Discovery must not surface skills requiring tools explicitly denied (`I2`) to the requesting agent (`PROPOSED`).

**11. Error Handling & Edge Cases**
- Zero matches: return empty list cleanly.

**12. Dependencies**
Hard: `C1`, `C5`, `C6`.

**13. Constraints & Limitations**
Only validated skills are discoverable for execution.

**14. Acceptance Criteria**
- `AC-C4-001`: Given 5 installed skills (3 valid/enabled, 1 disabled, 1 invalid), when Skill Discovery searches for a matching keyword, then only matching valid and enabled skills are returned for agent execution.

**15. Verification Method**
Integration Test (`AC-C4-001`).

**16. Open Decisions**
- `PROPOSED`: Keyword/FTS5 matching for skill discovery in MVP.

---

#### C5 — Skill Installation, Management & Custom Skills

**1. Overview**
User and CLI workflows to install, enable, disable, update, remove, and author custom skills.

**2. Objective**
Gives users full lifecycle control over built-in, imported, and custom skills.

**3. User Stories**
- As a user, I want to create custom skills and enable/disable installed skills in the Dashboard, so that I can tailor agent behavior to my projects.

**4. Functional Requirements**
- `FR-C5-001`: Users shall be able to install/import, enable, disable, update, and delete skills via Control Dashboard (`Section 7.3`) and CLI (`L4`).
- `FR-C5-002`: Users shall be able to create and edit custom `SKILL.md` skills stored in the user-managed skills directory.
- `FR-C5-003`: Installing or updating a skill shall automatically trigger `C6` (Skill Validation) and require explicit user confirmation before enabling any elevated permissions (`Section 6.3`).

**5. Inputs**
Skill package/path/editor content, user lifecycle actions (enable/disable/update/delete).

**6. Outputs**
Updated `skills` DB rows, skill files on disk, and `I7` audit log entries.

**7. Expected Workflow**
1. User installs/creates a skill.
2. System writes files, runs `C6` validation.
3. User reviews requested permissions and explicitly enables skill.
4. Skill becomes available to `C4` and `M9` (Backup & Restore).

**8. System Components & Interactions**
Skills System, Validation (`C6`), Security (`I1`, `I3`, `I7`), Backup (`M9`), Control Dashboard (`H1`), CLI (`L4`).

**9. Data Requirements**
`skills` DB records + user-managed skill files on filesystem (`Section 12.3`).

**10. Permissions & Security**
**Never auto-trust on install** (`Section 6.3`); installing a skill never silently grants new permissions (`Part IV 4.3`).

**11. Error Handling & Edge Cases**
- Version conflict or validation failure on update: preserve previous working version (`PROPOSED`).

**12. Dependencies**
Hard: `C1`, `C6`, `I1`, `I3`. Optional: `L4`, `L6`, `M9`.

**13. Constraints & Limitations**
Must be included in backups (`Section 12.3`).

**14. Acceptance Criteria**
- `AC-C5-001`: Given a newly installed third-party skill requesting terminal tool access, when installation completes, then the skill remains disabled/untrusted until validated (`C6`) and explicitly approved/enabled by the user.
- `AC-C5-002`: Given a user-created custom skill passing `C6` validation, when enabled, then it appears in `C4` Skill Discovery.

**15. Verification Method**
Integration Test (`AC-C5-002`), Security Test (`AC-C5-001`).

**16. Open Decisions**
- `OPEN DECISION`: Skill versioning/update source format (`PROPOSED`: semantic versioning in `SKILL.md`).

---

#### C6 — Skill Validation

**1. Overview**
Automated structural, dependency, and security validation gate executed before any skill can be activated.

**2. Objective**
Blocks malformed, broken, or malicious skills (`Section 6.3`).

**3. User Stories**
- As the Security Layer, I want every skill validated for schema, dependencies, and permission requests before activation, so that untrusted skills cannot compromise the system.

**4. Functional Requirements**
- `FR-C6-001`: Validation shall verify `SKILL.md` format (`C1`), required metadata, referenced tool existence (`D1`), and declared permission bounds (`I1`).
- `FR-C6-002`: Validation shall flag any `Prohibited` or `High`-risk permission requests for `I3` (Approval System).
- `FR-C6-003`: Skills failing validation shall be marked `invalid` and blocked from `C2` (Dynamic Loading).

**5. Inputs**
Parsed `SKILL.md` (`C1`), supporting files, `D1` Tool Registry, `I2` Denylists.

**6. Outputs**
Validation report (pass/fail, warnings, permission summary) and `validation_status` update.

**7. Expected Workflow**
1. Triggered on skill install, edit, update, or `M1` proposal.
2. Checks structure, tool references, and permission requests.
3. Saves validation status and surfaces findings to user.

**8. System Components & Interactions**
Skills System, Tool Registry (`D1`), Security Layer (`I1`–`I3`, `I7`).

**9. Data Requirements**
`validation_status` and `validation_errors` stored in `skills`.

**10. Permissions & Security**
Enforces *Default deny* (`Section 6.1`).

**11. Error Handling & Edge Cases**
- Missing referenced tool: mark invalid or warn as missing dependency.

**12. Dependencies**
Hard: `C1`, `D1`, `I1`, `I2`.

**13. Constraints & Limitations**
Static validation cannot guarantee semantic safety of natural-language instructions; runtime `I1`–`I3` and `I10` still enforce boundaries.

**14. Acceptance Criteria**
- `AC-C6-001`: Given a skill referencing a `Prohibited` tool or malformed `SKILL.md`, when validation runs, then the skill is marked `invalid` and blocked from activation.

**15. Verification Method**
Unit Test (`AC-C6-001`), Security Test (`AC-C6-001`).

**16. Open Decisions**
- `CONFIRMED`: Validation required before activation.

---

### D. Tool & Integration System

#### D1 — Tool Registry

**1. Overview**
Centralized backend catalog (`tool_registry`) managing all built-in, custom (`D8`), plugin (`L1`), and MCP (`D7`) tools, their JSON schemas, risk tiers, and availability.

**2. Objective**
Provides a single authoritative source of truth for tool capabilities and permissions.

**3. User Stories**
- As the Agent Runtime, I want a single registry of all tools and schemas, so that discovery, validation, and permission checks are consistent.

**4. Functional Requirements**
- `FR-D1-001`: The registry shall store unique `tool_id`, name, source (`builtin`/`custom`/`mcp`/`plugin`), JSON schema, risk tier (`Section 4.4`), and `enabled` flag.
- `FR-D1-002`: Duplicate tool IDs from external sources (`D7`, `D8`, `L1`) shall be namespaced or rejected to prevent built-in tool shadowing.

**5. Inputs**
Built-in tool definitions, `D7` MCP tool discoveries, `D8` custom tool definitions, `L1` plugin registrations.

**6. Outputs**
Query responses for `D10` (Tool Discovery), `M7` (Schema Discovery), and `H1` (Dashboard -> Tools).

**7. Expected Workflow**
1. Built-in tools register at startup.
2. External tools register dynamically upon verified connection/activation.
3. `A3` queries registry on every tool call.

**8. System Components & Interactions**
Tool Registry, Agent Runtime (`A3`), Security (`D9`, `I2`), MCP (`D7`), Custom Tools (`D8`), Plugins (`L1`).

**9. Data Requirements**
`tool_registry` (tool_id, name, source, schema_json, risk_tier, enabled, metadata); owned by Agent/Tool subsystem.

**10. Permissions & Security**
External tools cannot overwrite or shadow built-in security-critical tools.

**11. Error Handling & Edge Cases**
- Invalid schema on registration: reject registration and log error (`K3`).

**12. Dependencies**
Hard: `M7`. Optional: `D7`, `D8`, `L1`.

**13. Constraints & Limitations**
Must stay synchronized when MCP servers or plugins disconnect.

**14. Acceptance Criteria**
- `AC-D1-001`: Given a custom or MCP tool attempting to register with the same un-namespaced ID as a built-in tool, when registration runs, then the registry namespaces or rejects it without shadowing the built-in tool.

**15. Verification Method**
Unit Test (`AC-D1-001`), Security Test (`AC-D1-001`).

**16. Open Decisions**
- `PROPOSED`: Namespace prefix format `<source>:<server>:<tool>` for external tools.

---

#### D2 — Filesystem Tools

**1. Overview**
Built-in tools for listing directories, reading, writing, editing, searching, moving, and deleting files within permitted workspaces.

**2. Objective**
Enables real file/codebase manipulation by agents.

**3. User Stories**
- As an agent, I want safe filesystem tools scoped to my workspace, so that I can read and modify project files without touching unrelated system files.

**4. Functional Requirements**
- `FR-D2-001`: Filesystem tools shall support `list_dir`, `read_file`, `write_file`, `edit_file`, `search_files`, `move_file`, and `delete_file`.
- `FR-D2-002`: Every path shall be canonicalized and verified against `I6` (Workspace Isolation) before any OS I/O occurs.
- `FR-D2-003`: Destructive operations (e.g., `delete_file`, mass overwrite) shall require `I3` approval per `Section 4.4` risk policy.

**5. Inputs**
Tool arguments (paths, offsets, content/edits), active `workspace_id`, `I1` profile.

**6. Outputs**
File contents, directory listings, diff/write confirmation, `D11` log, optional `G7` checkpoint.

**7. Expected Workflow**
1. `A3` dispatches filesystem tool call.
2. Canonicalize path and verify `I6` boundary.
3. Check `D9` / `I3` approval.
4. Create `G7` checkpoint if modifying/deleting.
5. Perform I/O and return result.

**8. System Components & Interactions**
Tool Registry, Workspace Manager (`G1`–`G2`, `G7`), Security (`I3`, `I6`), Execution Logs (`D11`).

**9. Data Requirements**
Reads/writes workspace files on disk; logs execution metadata in `tool_executions`.

**10. Permissions & Security**
Must block `../` traversal and symlinks resolving outside workspace (`I6`, `Section 6.3`).

**11. Error Handling & Edge Cases**
- File not found, permission denied, binary file read, or oversized file: return structured error without crashing.

**12. Dependencies**
Hard: `D1`, `D9`, `I6`, `G1`. Optional: `G7`, `I3`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for max single-read file size.

**14. Acceptance Criteria**
- `AC-D2-001`: Given a workspace root `/projects/app`, when an agent attempts `read_file` or `write_file` on `/etc/passwd` or `../../other_project/secret.txt`, then the tool rejects the operation and logs a security violation.
- `AC-D2-002`: Given a valid file inside the workspace, when `write_file` / `edit_file` runs with permission, then the file is updated on disk and logged in `D11`.

**15. Verification Method**
Security Test (`AC-D2-001`), Integration Test (`AC-D2-002`).

**16. Open Decisions**
- `OPEN DECISION`: Default max read byte/line limit per tool call (`PROPOSED`: configurable cap).

---

#### D3 — Terminal Tools

**1. Overview**
Built-in tool allowing agents to run permitted OS shell/terminal commands inside workspace and sandbox constraints.

**2. Objective**
Enables running compilers, test suites, linters, package managers, and scripts.

**3. User Stories**
- As an agent, I want to run build and test commands in the workspace, so that I can verify my code changes.

**4. Functional Requirements**
- `FR-D3-001`: Terminal tools shall execute commands with working directory restricted to the permitted workspace (`I6`) and capture stdout, stderr, and exit code.
- `FR-D3-002`: Commands shall be evaluated against command policy (`Section 6.3`), risk tier (`Section 4.4`), `I3` (Approval System), and `I5` (Sandbox Execution).
- `FR-D3-003`: Commands exceeding configured timeout shall be terminated via `D4` (Process Management).

**5. Inputs**
Command string/args, working directory, timeout override (bounded), `I1` profile.

**6. Outputs**
Exit code, bounded stdout/stderr (secret-redacted `I4`), `D11` execution log.

**7. Expected Workflow**
1. `A3` validates terminal tool call.
2. Checks command denylist (`Prohibited`) and risk tier (`I3` approval if `High`/`Medium`).
3. Spawns process via `D4` under `I5` sandbox & `I6` cwd.
4. Streams/captures output, redacts secrets (`I4`), returns result.

**8. System Components & Interactions**
Tool Registry, Process Management (`D4`), Security (`I3`, `I4`, `I5`, `I6`), Execution Logs (`D11`).

**9. Data Requirements**
Command, exit code, duration, redacted output stored in `tool_executions`.

**10. Permissions & Security**
Dangerous commands require explicit `I3` approval or are `Prohibited` (`Section 4.4`, `Section 6.3`); secrets scrubbed from output (`I4`).

**11. Error Handling & Edge Cases**
- Timeout: kill process tree, return partial output + timeout error.
- Non-zero exit code: return exit code and stderr accurately (never report success).

**12. Dependencies**
Hard: `D1`, `D4`, `D9`, `I3`, `I4`, `I5`, `I6`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for default command timeout and output buffer cap.

**14. Acceptance Criteria**
- `AC-D3-001`: Given a `Prohibited` or dangerous command requiring approval without user approval, when invoked, then execution is blocked or paused at `AWAITING_APPROVAL`.
- `AC-D3-002`: Given a permitted command that runs longer than the configured timeout, when timeout expires, then `D4` terminates the process and returns a timeout error.

**15. Verification Method**
Security Test (`AC-D3-001`), Integration Test (`AC-D3-002`).

**16. Open Decisions**
- `OPEN DECISION`: Concrete sandboxing mechanism (`I5`) and default command timeout.

---

#### D4 — Process Management

**1. Overview**
Backend lifecycle management for OS processes spawned by agent tools—starting, monitoring, streaming output, sending input, and terminating processes.

**2. Objective**
Prevents orphaned background processes and gives users visibility and kill control over agent-spawned commands.

**3. User Stories**
- As a user, I want to see and terminate long-running processes started by agents, so that hung builds or dev servers do not leak resources.

**4. Functional Requirements**
- `FR-D4-001`: The backend shall track every agent-spawned child process (PID, `task_id`, command, status, start time).
- `FR-D4-002`: Cancelling a task (`M4`) or shutting down Craftoria shall cleanly terminate associated child processes.

**5. Inputs**
Spawn requests (`D3`, `D8`), stdin input, termination signals (`M4`, timeout).

**6. Outputs**
Process status updates, stdout/stderr streams, termination confirmations.

**7. Expected Workflow**
1. Tool requests process spawn via Tokio process manager.
2. Process registered in active process table linked to `task_id`.
3. Output buffered/streamed; on exit or kill, table updated and handle cleaned up.

**8. System Components & Interactions**
Terminal Tools (`D3`), Session Steering (`M4`), Sandbox Execution (`I5`), Runtime Monitoring (`K4`).

**9. Data Requirements**
In-memory active process table + completion metadata in `tool_executions`.

**10. Permissions & Security**
Processes inherit `I5` sandbox and `I6` workspace restrictions.

**11. Error Handling & Edge Cases**
- Unresponsive process to graceful signal: escalate to force kill (`SIGKILL`/TerminateProcess).

**12. Dependencies**
Hard: `I5`, `I6`. Optional: `D3`, `M4`, `K4`.

**13. Constraints & Limitations**
OS-specific process-group handling required across Windows/Linux/macOS.

**14. Acceptance Criteria**
- `AC-D4-001`: Given an active background process spawned by a task, when the user cancels the task via `M4`, then the child process is terminated and removed from active processes.

**15. Verification Method**
Integration Test (`AC-D4-001`).

**16. Open Decisions**
- `PROPOSED`: Configurable max concurrent child processes per workspace/instance.

---

#### D5 — Web Search & Fetch

**1. Overview**
Tools enabling agents to perform web searches and fetch/extract readable content from HTTP/HTTPS URLs.

**2. Objective**
Supports research, documentation lookup, and fact verification tasks.

**3. User Stories**
- As an agent, I want to search the web and read documentation pages, so that I can answer questions using current external information.

**4. Functional Requirements**
- `FR-D5-001`: Web Search shall query a configured search provider and return structured results (title, URL, snippet).
- `FR-D5-002`: Web Fetch shall retrieve HTTP/HTTPS URLs via `Reqwest` with timeout, response size cap, and HTML-to-text/markdown extraction.
- `FR-D5-003`: All fetched external content shall be tagged/isolated as untrusted per `I10`.

**5. Inputs**
Search query or target URL, search provider config (`L5`), `D9` permissions.

**6. Outputs**
Sanitized search results or extracted page text + URL citations.

**7. Expected Workflow**
1. Agent invokes `web_search` or `web_fetch`.
2. Backend checks `D9` permissions and URL/SSRF policy.
3. Executes HTTP request via `Reqwest`.
4. Isolates content per `I10` and returns to `A1`.

**8. System Components & Interactions**
Tool Registry, `Reqwest` HTTP client, Security (`D9`, `I10`), Execution Logs (`D11`).

**9. Data Requirements**
URL, status code, redacted/truncated response logged in `tool_executions`.

**10. Permissions & Security**
Untrusted content defense (`I10`); block internal/private IP/loopback SSRF targets unless explicitly allowed (`PROPOSED`).

**11. Error Handling & Edge Cases**
- HTTP 4xx/5xx, timeout, or binary/oversized payload: return structured error without crashing.

**12. Dependencies**
Hard: `D1`, `D9`, `I10`. Optional: external search API key (`I4`).

**13. Constraints & Limitations**
Requires internet access; degrades gracefully offline (`Section 1.2 #10`). `OPEN DECISION — Target value requires confirmation.` for max fetch size/timeout.

**14. Acceptance Criteria**
- `AC-D5-001`: Given a valid public URL, when `web_fetch` runs with permission, then extracted text is returned wrapped in untrusted-content boundaries (`I10`).
- `AC-D5-002`: Given an unreachable URL or offline environment, when `web_fetch` runs, then a clear network error is returned without crashing the backend.

**15. Verification Method**
Integration Test (`AC-D5-001`, `AC-D5-002`), Security Test (`AC-D5-001`).

**16. Open Decisions**
- `OPEN DECISION`: Default search provider(s) and SSRF allowlist exceptions for local services.

---

#### D6 — Browser Automation

**1. Overview**
Controlled browser automation tool enabling navigation, clicking, typing, form interaction, DOM inspection, and screenshot capture.

**2. Objective**
Handles interactive web workflows and UI testing where static HTTP fetch (`D5`) is insufficient.

**3. User Stories**
- As an agent, I want to interact with dynamic web pages and capture screenshots, so that I can test web apps or extract rendered content.

**4. Functional Requirements**
- `FR-D6-001`: Browser Automation shall support isolated browser sessions for navigation, element interaction, text/DOM extraction, and screenshot capture (`G5`/`J2`).
- `FR-D6-002`: Sensitive actions (credential submission, financial/destructive web actions) shall require `I3` approval.

**5. Inputs**
Browser action commands (URL, selector, input text), timeout, `D9` permissions.

**6. Outputs**
DOM/text extracts, action status, screenshot artifacts (`G5`), `D11` logs.

**7. Expected Workflow**
1. Agent invokes browser tool.
2. Backend checks `D9` / `I3` (approval for sensitive domains/actions).
3. Executes action in isolated headless/controlled browser context.
4. Returns extracted data or screenshot artifact; tags page text per `I10`.

**8. System Components & Interactions**
Tool Registry, Vision (`J2`), Artifact Management (`G5`), Security (`I3`, `I10`), Process Management (`D4`).

**9. Data Requirements**
Transient browser session state; screenshots persisted as `artifacts` (`G5`).

**10. Permissions & Security**
Page content is untrusted (`I10`); never auto-fill stored secrets (`I4`) without explicit user approval (`I3`).

**11. Error Handling & Edge Cases**
- Missing browser binary/driver, selector timeout, or page crash: clean up browser process and return structured error.

**12. Dependencies**
Hard: `D1`, `D9`, `I3`, `I10`. Optional: `J2`, `G5`.

**13. Constraints & Limitations**
Higher RAM/CPU overhead; optional external browser runtime dependency (`OPEN DECISION`).

**14. Acceptance Criteria**
- `AC-D6-001`: Given a permitted browser navigation and screenshot action, when executed, then the page loads in an isolated context and saves a valid screenshot artifact (`G5`).

**15. Verification Method**
Integration Test (`AC-D6-001`), Security Test (`I10` isolation).

**16. Open Decisions**
- `OPEN DECISION`: Browser automation engine (e.g., WebDriver/CDP sidecar) and whether it is bundled or optional in Docker.

---

#### D7 — MCP Integration

**1. Overview**
Client support for Model Context Protocol (MCP) servers, allowing Craftoria agents to discover and invoke external MCP tools and resources.

**2. Objective**
Connects Craftoria to standardized external tool ecosystems without bespoke core code per integration.

**3. User Stories**
- As a user, I want to connect MCP servers in the Dashboard and govern their tools with Craftoria permissions, so that my agents can safely use external capabilities.

**4. Functional Requirements**
- `FR-D7-001`: Craftoria shall connect to configured MCP servers (stdio/HTTP/SSE transports), discover tools into `D1`, and proxy `A3` invocations.
- `FR-D7-002`: MCP servers and their tools shall be untrusted by default (`Section 6.3`) and require explicit permission assignment (`D9`, `I2`) and `I3` approval for high-risk actions.

**5. Inputs**
MCP server configs (`L5`/Dashboard), MCP tool schemas, tool call arguments.

**6. Outputs**
Namespaced tools in `D1`, proxied tool outputs wrapped per `I10`, `D11` logs, `K8` health status.

**7. Expected Workflow**
1. User registers MCP server.
2. Backend connects, fetches tool list (`M7`), registers namespaced tools in `D1` (disabled or permission-gated by default).
3. User enables/permits tools.
4. On `A3` call, backend proxies request, logs to `D11`, and isolates output (`I10`).

**8. System Components & Interactions**
Tool Registry (`D1`), Security (`D9`, `I2`, `I3`, `I4`, `I10`), Process Management (`D4` for stdio servers), Health Checks (`K8`).

**9. Data Requirements**
MCP server configurations and connection status in SQLite/`L5`.

**10. Permissions & Security**
**Never auto-trusted on install** (`Section 6.3`); MCP outputs treated as untrusted (`I10`); secrets passed via `I4`.

**11. Error Handling & Edge Cases**
- MCP server crash/disconnect: mark server unhealthy (`K8`), unregister/disable live tools cleanly, return clear error to active task.

**12. Dependencies**
Hard: `D1`, `D9`, `M7`, `I10`. Optional: `D4`, `K8`.

**13. Constraints & Limitations**
Stdio MCP servers must respect `I5` sandbox/process limits.

**14. Acceptance Criteria**
- `AC-D7-001`: Given a newly connected MCP server exposing tools, when discovery finishes, then its tools appear in `D1` as namespaced entries and cannot be executed until permitted by `D9`/`I1`.
- `AC-D7-002`: Given an MCP server that disconnects mid-task, when a tool call is attempted, then the runtime returns a clean integration error and marks the server unhealthy.

**15. Verification Method**
Integration Test (`AC-D7-001`, `AC-D7-002`), Security Test (`AC-D7-001`).

**16. Open Decisions**
- `CONFIRMED`: MCP integration required; never implicitly trusted.

---

#### D8 — Custom Tools

**1. Overview**
User- and developer-defined tools registered with JSON schemas, execution handlers, risk levels, and permission requirements.

**2. Objective**
Lets users tailor agent capabilities to internal scripts, APIs, or local utilities.

**3. User Stories**
- As a developer, I want to register a custom tool with a schema and permission level, so that my agents can invoke my project-specific scripts safely.

**4. Functional Requirements**
- `FR-D8-001`: Users/developers shall be able to define custom tools with unique ID, JSON schema (`M7`), handler specification, and risk tier (`Section 4.4`).
- `FR-D8-002`: Custom tools shall execute under `D9`, `I3`, `I5`, and `I6` identical to built-in/external tools.

**5. Inputs**
Custom tool definition (schema, handler, risk tier), runtime arguments.

**6. Outputs**
Registered entry in `D1`, execution result, `D11` log.

**7. Expected Workflow**
1. User registers custom tool via config (`L5`), Dashboard, or SDK (`L7`).
2. Schema validated and added to `D1`.
3. Invoked via `A3` under `D9`/`I3`/`I5`.

**8. System Components & Interactions**
Tool Registry (`D1`), Extension SDK (`L7`), Security (`D9`, `I3`, `I5`, `I6`), Execution Logs (`D11`).

**9. Data Requirements**
Stored in `tool_registry` / `L5` config.

**10. Permissions & Security**
Not implicitly trusted (`Section 6.3`); defaults to requiring explicit enablement and `High` risk if undeclared (`PROPOSED`).

**11. Error Handling & Edge Cases**
- Invalid handler or schema: reject registration with actionable diagnostic error.

**12. Dependencies**
Hard: `D1`, `D9`, `M7`. Optional: `L7`, `I5`.

**13. Constraints & Limitations**
Cannot bypass `I2` denylists or `I6` workspace isolation.

**14. Acceptance Criteria**
- `AC-D8-001`: Given a custom tool with a valid schema registered and permitted, when an agent invokes it with valid arguments, then it executes under `I5`/`I6` and logs to `D11`.

**15. Verification Method**
Integration Test (`AC-D8-001`).

**16. Open Decisions**
- `PROPOSED`: Supported custom tool handler types for MVP (e.g., sandboxed script/HTTP webhook vs. compiled plugin).

---

#### D9 — Tool Permissions

**1. Overview**
Runtime enforcement layer deciding which tools an agent/subagent can discover (`D10`) and execute (`A3`), and under which constraints.

**2. Objective**
Enforces least privilege (`Section 6.1 #2`) across all agent tool usage.

**3. User Stories**
- As a user, I want to restrict a research subagent to read-only and web tools, so that it cannot modify files or run shell commands.

**4. Functional Requirements**
- `FR-D9-001`: Tool Permissions shall evaluate `I1` (Permission Profile) and `I2` (Allow/Deny Tool Lists) on both tool discovery (`D10`) and tool invocation (`A3`).
- `FR-D9-002`: Any tool not explicitly allowed shall be denied by default (`Section 6.1 #1`).

**5. Inputs**
`agent_id`, `role_id`, `I1` profile, `I2` lists, `tool_id`, target resource/workspace.

**6. Outputs**
Authorization decision (`Allow`, `RequireApproval`, `Deny`) and `I7` audit record on denial.

**7. Expected Workflow**
1. Agent requests tool list (`D10`) or invokes tool (`A3`).
2. Evaluates `I2` denylist -> `I2` allowlist -> `I1` profile -> `Section 4.4` risk tier.
3. Returns decision.

**8. System Components & Interactions**
Security Layer (`I1`, `I2`, `I3`, `I7`), Tool Registry (`D1`, `D10`), Agent Runtime (`A3`).

**9. Data Requirements**
Reads `permissions` and `tool_registry`; writes denials to `audit_logs`.

**10. Permissions & Security**
Default deny; subagents cannot exceed parent/profile grants (`Section 10.2`).

**11. Error Handling & Edge Cases**
- Missing permission profile on agent: fall back to strictest deny-all profile.

**12. Dependencies**
Hard: `D1`, `I1`, `I2`, `I9`.

**13. Constraints & Limitations**
Must be evaluated on backend for every invocation (never trust client-side filtering alone).

**14. Acceptance Criteria**
- `AC-D9-001`: Given an agent with a read-only permission profile, when it queries `D10` or attempts `write_file`/`terminal`, then write/terminal tools are excluded/rejected and an audit event is recorded.

**15. Verification Method**
Security Test (`AC-D9-001`), Unit Test (`AC-D9-001`).

**16. Open Decisions**
- `CONFIRMED`: Default-deny permission model.

---

#### D10 — Tool Discovery

**1. Overview**
Dynamic filtering/search of available, permitted tools in `D1` for agents and users.

**2. Objective**
Helps agents find relevant tools without flooding context with every registered MCP/custom tool.

**3. User Stories**
- As an agent, I want to search available tools by capability, so that I can pick the right tool without loading hundreds of unused schemas.

**4. Functional Requirements**
- `FR-D10-001`: Tool Discovery shall return only enabled tools in `D1` permitted for the requesting agent under `D9`.
- `FR-D10-002`: Results shall include tool identifiers, descriptions, and references to `M7` schemas.

**5. Inputs**
Query/category filter, requesting `agent_id`.

**6. Outputs**
Filtered list of permitted tools.

**7. Expected Workflow**
1. Agent or UI requests tool discovery.
2. Filters `D1` by `enabled` and `D9`.
3. Returns matching tools.

**8. System Components & Interactions**
Tool Registry (`D1`), Tool Permissions (`D9`), Tool Schema Discovery (`M7`).

**9. Data Requirements**
Reads `tool_registry` and `permissions`.

**10. Permissions & Security**
Denied tools must never be leaked through discovery.

**11. Error Handling & Edge Cases**
- No permitted matches: return empty list.

**12. Dependencies**
Hard: `D1`, `D9`, `M7`.

**13. Constraints & Limitations**
Must stay fast as MCP tool count grows.

**14. Acceptance Criteria**
- `AC-D10-001`: Given 20 registered tools where 5 are denied for Agent X, when Agent X runs Tool Discovery, then none of the 5 denied tools appear in the results.

**15. Verification Method**
Integration Test (`AC-D10-001`), Security Test (`AC-D10-001`).

**16. Open Decisions**
- `PROPOSED`: Support category tags + keyword search in `tool_registry`.

---

#### D11 — Execution Logs

**1. Overview**
Persistent, searchable log (`tool_executions`) of every tool invocation, its arguments, status, duration, and output/error.

**2. Objective**
Provides full operational transparency and debugging for agent tool calls.

**3. User Stories**
- As a user, I want to inspect every tool call an agent made, including inputs and outputs, so that I can verify what happened during a task.

**4. Functional Requirements**
- `FR-D11-001`: Every tool call attempt (succeeded, failed, denied, timed out) shall create a `tool_executions` record in SQLite.
- `FR-D11-002`: Arguments and outputs shall be scrubbed for secrets (`I4`) before persistence.

**5. Inputs**
Tool invocation metadata, redacted args/outputs, duration, status, `task_id`, `agent_id`.

**6. Outputs**
Persisted `tool_executions` rows queryable by `K9` (Debugging UI) and `M8` (Data Export).

**7. Expected Workflow**
1. `A3` starts tool call -> writes `started` record (or updates on completion).
2. Tool finishes/fails -> redacts secrets (`I4`) -> commits final status and output.

**8. System Components & Interactions**
Agent Runtime (`A3`), Database (`tool_executions`), Security (`I4`), Debugging UI (`K9`), Data Export (`M8`).

**9. Data Requirements**
`tool_executions` (execution_id, task_id, agent_id, tool_name, args_redacted, status, output_redacted, duration_ms, created_at).

**10. Permissions & Security**
Secrets must be redacted (`I4`); authenticated access only (`I8`).

**11. Error Handling & Edge Cases**
- Very large tool output: truncate stored log preview with size metadata (`PROPOSED`).

**12. Dependencies**
Hard: `A3`, `I4`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for log retention and max output bytes stored per execution.

**14. Acceptance Criteria**
- `AC-D11-001`: Given a tool call whose arguments or output contain a registered secret (`I4`), when the execution is logged in `tool_executions`, then the secret value is replaced with a redaction marker.

**15. Verification Method**
Security Test (`AC-D11-001`), Integration Test (`AC-D11-001`).

**16. Open Decisions**
- `OPEN DECISION`: Log retention period and max stored output size per tool call.

---

### E. Multi-Agent System

#### E1 — Subagent Delegation

**1. Overview**
Mechanism for a Main Agent to delegate focused sub-tasks to specialized subagents (`subagent_runs`) with defined roles, isolated contexts, and scoped permissions (`Section 4.1`).

**2. Objective**
Enables divide-and-conquer execution on complex tasks without bloating the Main Agent's context.

**3. User Stories**
- As a Main Agent, I want to delegate specialized sub-tasks to subagents with scoped permissions, so that work proceeds cleanly in parallel or in isolation.

**4. Functional Requirements**
- `FR-E1-001`: Main Agent shall be able to spawn subagent runs specifying `role`, `brief`, `workspace_scope`, and `permission_profile`.
- `FR-E1-002`: Each subagent shall receive an isolated context (`E3`) and report results or errors back to its parent (`E8`, `E9`).
- `FR-E1-003`: Subagents shall never receive permissions exceeding those granted by their assigned profile or parent boundary (`Section 10.2`).

**5. Inputs**
Delegation brief, target `role_id` (`E4`), `workspace_scope`, `permission_profile` (`I1`).

**6. Outputs**
`subagent_runs` record, child `task_id`, `subagent.spawned` event (visualized by `W13`), and final subagent result.

**7. Expected Workflow**
1. Main Agent calls delegation mechanism.
2. Orchestrator validates permissions/depth limits (`E9`), creates `subagent_runs` row.
3. Spawns isolated Tokio task (`E2`/`E7`).
4. Subagent executes `A1` loop and returns result to `E8`.

**8. System Components & Interactions**
Multi-Agent Orchestrator, Agent Runtime (`A1`), Security (`I1`, `I6`), Event System, World Event Adapter (`W13`).

**9. Data Requirements**
`subagent_runs` (run_id, parent_task_id, agent_id, role_id, status, result_summary, timestamps); owned by Agent Domain.

**10. Permissions & Security**
Strict `E3` isolation and `I6` workspace boundary; cannot escalate privileges (`Section 10.2`).

**11. Error Handling & Edge Cases**
- Subagent fails or times out: propagate structured failure to Main Agent (`Section 4.3`) without faking success.

**12. Dependencies**
Hard: `A1`, `E3`, `E4`, `E7`, `E8`, `E9`, `I1`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for max delegation depth and concurrent subagents.

**14. Acceptance Criteria**
- `AC-E1-001`: Given a Main Agent delegating a task to a subagent with a restricted workspace/permission profile, when the subagent runs, then it completes within its isolated context and reports its result to the parent.
- `AC-E1-002`: Given a subagent attempting to access a workspace outside its granted permission, when it attempts access, then the system blocks access (`Section 10.2`).

**15. Verification Method**
Integration Test (`AC-E1-001`), Security Test (`AC-E1-002`).

**16. Open Decisions**
- `OPEN DECISION`: Max recursion depth and max active subagent count (`PROPOSED`: configurable limits).

---

#### E2 — Parallel Execution

**1. Overview**
Concurrent execution of multiple independent subagents, batch items, or workflow branches on the Tokio async runtime.

**2. Objective**
Reduces total wall-clock time for multi-part tasks.

**3. User Stories**
- As a user, I want independent subagents to run concurrently, so that multi-file or multi-source tasks finish faster.

**4. Functional Requirements**
- `FR-E2-001`: The orchestrator shall execute eligible independent tasks/subagents concurrently on Tokio.
- `FR-E2-002`: Parallel execution shall respect configured concurrency limits, provider rate limits, and `W42` (Compute Budget).

**5. Inputs**
Set of independent subagent tasks or workflow branches.

**6. Outputs**
Concurrent execution streams, aggregated results (`E8`), and parallel status events.

**7. Expected Workflow**
1. Orchestrator identifies independent runnable tasks.
2. Dispatches up to max-concurrency Tokio tasks.
3. Awaits completion/failure of each branch and feeds `E8`.

**8. System Components & Interactions**
Multi-Agent Orchestrator, Tokio runtime, Database (serialized SQLite writer), Provider Router (`A6`), Compute Budget (`W42`).

**9. Data Requirements**
Individual `subagent_runs` / `tasks` rows updated atomically.

**10. Permissions & Security**
Each concurrent branch maintains independent `E3` isolation.

**11. Error Handling & Edge Cases**
- One branch fails: configurable fail-fast vs. collect-all-results (`PROPOSED`); never lose other branches' completed work.
- SQLite write contention: handled via serialized/queued writes (`Section 5.1`).

**12. Dependencies**
Hard: `E1`, `E3`, `E7`. Optional: `M5`, `M6`, `W42`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for default concurrency cap.

**14. Acceptance Criteria**
- `AC-E2-001`: Given 3 independent subagent tasks, when executed in parallel, then all 3 run concurrently without cross-context leakage and all 3 results are collected by `E8`.

**15. Verification Method**
Integration Test (`AC-E2-001`), Performance Test (`AC-E2-001`).

**16. Open Decisions**
- `OPEN DECISION`: Default max concurrent subagents/tasks.

---

#### E3 — Agent Isolation

**1. Overview**
Strict separation of context, session memory, permissions, workspace scope, and runtime state between agents and subagents.

**2. Objective**
Prevents cross-task contamination, race conditions, and privilege leaks.

**3. User Stories**
- As a system architect, I want each subagent isolated from unrelated sessions and workspaces, so that parallel or delegated runs remain safe and predictable.

**4. Functional Requirements**
- `FR-E3-001`: Each agent/subagent instance shall have an isolated `A4` context, `B4` session memory, `I1` permission profile, and `I6` workspace scope.
- `FR-E3-002`: Agents shall share data only through explicit `E6` (Agent Communication) or `E8` (Result Aggregation).

**5. Inputs**
Agent/subagent spawn configuration.

**6. Outputs**
Isolated runtime execution boundary.

**7. Expected Workflow**
1. Orchestrator initializes new agent run.
2. Allocates dedicated context/memory/permission handle.
3. Enforces boundary on all memory (`B6`) and tool (`D9`) calls.

**8. System Components & Interactions**
Multi-Agent Orchestrator, Context Management (`A4`), Memory (`B6`), Security (`I1`, `I6`).

**9. Data Requirements**
Scoped `subagent_runs` and `memories` keys.

**10. Permissions & Security**
Core security boundary for multi-agent execution.

**11. Error Handling & Edge Cases**
- Attempted cross-scope read: deny and audit (`I7`).

**12. Dependencies**
Hard: `B6`, `I1`, `I6`.

**13. Constraints & Limitations**
Shared-workspace concurrent writes require careful task partitioning or patch merging (`PROPOSED`).

**14. Acceptance Criteria**
- `AC-E3-001`: Given two concurrently running subagents A and B, when Subagent A stores a session note or hits an error, then Subagent B's context and state remain unaffected.

**15. Verification Method**
Security Test (`AC-E3-001`), Integration Test (`AC-E3-001`).

**16. Open Decisions**
- `CONFIRMED`: Subagents have isolated context and scoped workspace/permissions (`Section 4.1`).

---

#### E4 — Agent Roles

**1. Overview**
Configurable role templates (`agent_roles`) defining an agent's responsibilities, system prompt, default model preferences, and permission profile.

**2. Objective**
Makes multi-agent specialization repeatable and easy to configure.

**3. User Stories**
- As a user, I want predefined and custom agent roles (e.g., Researcher, Developer, Reviewer), so that I can delegate tasks with appropriate instructions and permissions.

**4. Functional Requirements**
- `FR-E4-001`: The system shall store built-in and user-defined `agent_roles` in SQLite.
- `FR-E4-002`: Creating or spawning an agent/subagent with a role shall apply its instructions, tool allowances, and `I1` permission profile.

**5. Inputs**
Role definitions (name, description, system_prompt, default_model, `permission_profile_id`).

**6. Outputs**
Persisted `agent_roles` rows and configured agent instances.

**7. Expected Workflow**
1. User selects or creates a role in Dashboard.
2. Main Agent or user assigns role when launching an agent/subagent.
3. Runtime applies role settings at initialization.

**8. System Components & Interactions**
Agent Registry (`E5`), Subagent Delegation (`E1`), Permission Profiles (`I1`), Control Dashboard (`H1`).

**9. Data Requirements**
`agent_roles` (role_id, name, description, system_prompt, permission_profile_id, default_model_id); owned by Agent Domain.

**10. Permissions & Security**
Roles cannot override `I2` denylists or bypass `I3` approval rules.

**11. Error Handling & Edge Cases**
- Deleting a role referenced by active agents: block deletion or prompt reassignment (`PROPOSED`).

**12. Dependencies**
Hard: `E5`, `I1`.

**13. Constraints & Limitations**
Role instructions cannot grant tools excluded by `I1`.

**14. Acceptance Criteria**
- `AC-E4-001`: Given a custom role with a specific system prompt and permission profile, when a subagent is spawned with that role, then it uses that prompt and is bound by that permission profile.

**15. Verification Method**
Integration Test (`AC-E4-001`).

**16. Open Decisions**
- `PROPOSED`: Set of default built-in roles shipped in MVP.

---

#### E5 — Agent Registry

**1. Overview**
Central catalog (`agents`) of configured agents, their identities, roles, models, workspaces, and live operational status.

**2. Objective**
Provides unified management and inspection of all agents in Control Dashboard and World View.

**3. User Stories**
- As a user, I want to create, configure, enable, and inspect my agents in one place, so that I can manage my AI workforce easily.

**4. Functional Requirements**
- `FR-E5-001`: Users shall be able to CRUD agents (`agents` entity) in the Control Dashboard and CLI.
- `FR-E5-002`: The registry shall expose each agent's live runtime status (`idle`, `running`, `paused`, `waiting`, `failed`).

**5. Inputs**
Agent configuration payloads, runtime status updates from `E7`.

**6. Outputs**
`agents` DB records, live agent status API/WebSocket updates.

**7. Expected Workflow**
1. User creates/configures agent in Dashboard.
2. Stored in SQLite `agents`.
3. Runtime queries registry when starting sessions or delegating.

**8. System Components & Interactions**
Agent Registry, Agent Lifecycle (`E7`), Control Dashboard (`H1`), World Event Adapter (`W38`).

**9. Data Requirements**
`agents` (agent_id, name, role_id, provider_model_pref, permission_profile_id, workspace_id, enabled); owned by Agent Domain.

**10. Permissions & Security**
Authenticated owner only (`I8`, `I9`).

**11. Error Handling & Edge Cases**
- Disabling an agent with active tasks: prevent new tasks while letting active tasks pause/finish cleanly.

**12. Dependencies**
Hard: `E4`, `I1`. Optional: `G1`, `A6`.

**13. Constraints & Limitations**
Must support a default Main Agent out of the box.

**14. Acceptance Criteria**
- `AC-E5-001`: Given a newly created agent in the Agent Registry, when the backend restarts, then the agent configuration persists and is available for new sessions.

**15. Verification Method**
Integration Test (`AC-E5-001`).

**16. Open Decisions**
- `CONFIRMED`: Agent management is a core Control Dashboard view (`Section 7.3`).

---

#### E6 — Agent Communication

**1. Overview**
Structured, backend-mediated message exchange between Main Agent, Subagents, and Workflow steps.

**2. Objective**
Coordinates multi-agent work cleanly with full traceability (`Section 5.4`) and without unsafe shared mutable state.

**3. User Stories**
- As a Main Agent, I want to send structured briefs to subagents and receive structured status/results, so that multi-agent collaboration is reliable and auditable.

**4. Functional Requirements**
- `FR-E6-001`: All parent-child and peer agent messages shall pass through the backend Event/Message bus with `correlation_id` and `causation_id`.
- `FR-E6-002`: Key delegation briefs and returned reports shall be persisted for inspection in `K9` (Debugging UI).

**5. Inputs**
Task brief, progress update, clarification relay, or result payload.

**6. Outputs**
Delivered message to target agent context and persisted trace/event record.

**7. Expected Workflow**
1. Sender agent emits structured message.
2. Backend validates target run (`E9`) and tags untrusted segments (`I10`).
3. Delivers to recipient and logs trace (`K1`).

**8. System Components & Interactions**
Multi-Agent Orchestrator, Event System (`Section 5.4`), Observability (`K1`, `K9`), Security (`I10`).

**9. Data Requirements**
Persisted inter-agent message/event records linked to `subagent_runs`.

**10. Permissions & Security**
Agents may only message authorized parent/child/workflow targets (`E9`); untrusted data remains tagged (`I10`).

**11. Error Handling & Edge Cases**
- Target subagent already terminated: return delivery-failed status to sender.

**12. Dependencies**
Hard: `E1`, `E9`, `K1`.

**13. Constraints & Limitations**
Must prevent message loops between agents.

**14. Acceptance Criteria**
- `AC-E6-001`: Given a parent agent sending a brief to a spawned subagent and receiving its report, when inspected in `K9`, then both messages are linked by `correlation_id` and persisted.

**15. Verification Method**
Integration Test (`AC-E6-001`).

**16. Open Decisions**
- `PROPOSED`: Direct peer-to-peer subagent messaging disabled in MVP unless routed via parent/workflow (`Section 4.1`).

---

#### E7 — Agent Lifecycle

**1. Overview**
Formal state machine controlling agent/subagent execution states: creation, initialization, running, pausing, waiting for input/approval, completion, failure, and termination.

**2. Objective**
Guarantees predictable resource cleanup, accurate status reporting, and restart recovery.

**3. User Stories**
- As the Orchestrator, I want every agent run to follow an explicit lifecycle state machine, so that UI status, cancellation, and recovery remain consistent.

**4. Functional Requirements**
- `FR-E7-001`: Every agent run shall follow valid state transitions (`Section 4.2`) persisted in SQLite (`K7`).
- `FR-E7-002`: Transitioning to `COMPLETED`, `FAILED`, or `CANCELLED` shall release runtime handles and terminate child processes (`D4`).

**5. Inputs**
Lifecycle triggers (start, pause, resume, approval_resolved, input_received, cancel, error, complete).

**6. Outputs**
Updated state in SQLite, emitted lifecycle events (`Section 5.4`), and cleanup actions.

**7. Expected Workflow**
1. Trigger received.
2. Validate allowed state transition.
3. Commit new state transactionally to SQLite.
4. Emit event to `H4` (WebSocket) and World Event Adapter.

**8. System Components & Interactions**
Agent Runtime, Multi-Agent Orchestrator, Database (`K7`), Process Management (`D4`), Event System.

**9. Data Requirements**
State machine status and transition timestamps in `tasks` / `subagent_runs`.

**10. Permissions & Security**
Only authorized user/parent/system triggers may transition lifecycle states (`I9`).

**11. Error Handling & Edge Cases**
- Invalid transition (e.g., resuming a `COMPLETED` task): reject with structured state-conflict error.

**12. Dependencies**
Hard: `K7`, `D4`.

**13. Constraints & Limitations**
Transitions must be atomic to avoid race conditions under parallel cancellation.

**14. Acceptance Criteria**
- `AC-E7-001`: Given a running agent with an active child process, when transitioned to `CANCELLED`/`FAILED`, then the state persists in SQLite and the child process is terminated.

**15. Verification Method**
Unit Test (state transitions), Integration Test (`AC-E7-001`).

**16. Open Decisions**
- `CONFIRMED`: Lifecycle states defined in `Section 4.2`.

---

#### E8 — Result Aggregation

**1. Overview**
Collects, validates, and synthesizes outputs from one or more subagents into a unified final deliverable for the user (`Section 4.1`).

**2. Objective**
Delivers a single coherent answer/output instead of raw, disconnected subagent fragments.

**3. User Stories**
- As a user, I want the Main Agent to combine results from all subagents into one clear summary and artifact list, so that I don't have to manually stitch outputs together.

**4. Functional Requirements**
- `FR-E8-001`: Main Agent shall collect completed outputs and failure reports from all child `subagent_runs`.
- `FR-E8-002`: If any subagent failed, the aggregator shall explicitly report partial results and failures rather than falsely reporting full success (`Section 4.2–4.3`).

**5. Inputs**
Child `subagent_runs` outputs, artifacts (`G5`), and error states.

**6. Outputs**
Consolidated final response (`A10`), linked `artifacts` (`G5`), and `Task Completion` event.

**7. Expected Workflow**
1. Child subagent runs finish (`COMPLETED` or `FAILED`).
2. Aggregator gathers outputs and checks for missing/failed pieces.
3. Main Agent synthesizes final response and commits `COMPLETED` (or `FAILED`/partial notice per task policy).

**8. System Components & Interactions**
Multi-Agent Orchestrator, Main Agent (`A1`), Artifact Management (`G5`).

**9. Data Requirements**
Reads `subagent_runs`; writes final `messages` and `tasks` result.

**10. Permissions & Security**
Aggregated artifacts remain subject to `G5` / `I6` workspace rules.

**11. Error Handling & Edge Cases**
- Partial subagent failure: surface exact failed subagent ID and error alongside succeeded outputs (`Section 4.3`).

**12. Dependencies**
Hard: `E1`, `E9`. Optional: `E2`, `G5`.

**13. Constraints & Limitations**
Must respect `A4` context limits when summarizing large subagent outputs.

**14. Acceptance Criteria**
- `AC-E8-001`: Given 2 subagents where Subagent 1 succeeds and Subagent 2 fails, when Result Aggregation runs, then the final output includes Subagent 1's findings and explicitly reports Subagent 2's failure.

**15. Verification Method**
Integration Test (`AC-E8-001`).

**16. Open Decisions**
- `PROPOSED`: Configurable policy per task/workflow on whether partial subagent failure marks parent `COMPLETED` (with warnings) or `FAILED`.

---

#### E9 — Parent-Child Tracking

**1. Overview**
Persistent lineage graph linking parent tasks/agents to all delegated child subagent runs (`subagent_runs`).

**2. Objective**
Enables execution tree visualization, cascading cancellation, cost rollup, and root-cause tracing.

**3. User Stories**
- As a user, I want to see which subagents were spawned by a task and cancel the entire tree if needed, so that nothing runs orphaned in the background.

**4. Functional Requirements**
- `FR-E9-001`: Every `subagent_runs` record shall store `parent_task_id`, `parent_agent_id`, and `root_correlation_id`.
- `FR-E9-002`: Cancelling a parent task (`M4`) shall cascade cancellation to all active descendant subagents.
- `FR-E9-003`: Token/cost usage (`K5`) of child runs shall be attributable to the parent task.

**5. Inputs**
Spawn metadata (`E1`), cancellation signals (`M4`).

**6. Outputs**
Queryable parent-child tree, cascading cancellations, rolled-up cost metrics.

**7. Expected Workflow**
1. `E1` spawns child -> `E9` records parent/root links.
2. UI/Debugging queries tree by `root_task_id`.
3. Parent cancel -> `E9` traverses active children and cancels each (`E7`).

**8. System Components & Interactions**
Multi-Agent Orchestrator, Database (`subagent_runs`), Session Steering (`M4`), Distributed Tracing (`K1`), Token & Cost Tracking (`K5`).

**9. Data Requirements**
Indexed `parent_task_id` and `root_correlation_id` in `subagent_runs` / `tasks`.

**10. Permissions & Security**
Enforces max delegation depth to prevent runaway spawn loops (`PROPOSED`).

**11. Error Handling & Edge Cases**
- Orphaned child on crash: `K6` recovery inspects parent status before resuming children.

**12. Dependencies**
Hard: `E1`, `E7`, `K1`. Optional: `M4`, `K5`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for max delegation depth.

**14. Acceptance Criteria**
- `AC-E9-001`: Given a parent task with two active child subagents, when the user cancels the parent task, then both child subagents are cancelled and marked terminated in SQLite.

**15. Verification Method**
Integration Test (`AC-E9-001`).

**16. Open Decisions**
- `OPEN DECISION`: Maximum delegation nesting depth (`PROPOSED`: default 3 levels).

---

### F. Automation & Scheduling

#### F1 — Cron Jobs

**1. Overview**
Scheduled automation using cron expressions (`scheduled_jobs`) to trigger agent tasks or workflows automatically on a calendar/time schedule.

**2. Objective**
Automates recurring maintenance, summaries, checks, and pipelines without manual intervention.

**3. User Stories**
- As a user, I want to schedule recurring agent tasks with cron expressions, so that routine checks run automatically.

**4. Functional Requirements**
- `FR-F1-001`: Users shall be able to create, edit, enable/disable, and delete cron jobs with standard cron expressions and timezone configuration (`PROPOSED`: local/UTC).
- `FR-F1-002`: The Tokio scheduler shall evaluate due jobs from persistent `scheduled_jobs` state (`F7`) and enqueue corresponding tasks/workflows.

**5. Inputs**
Cron expression, target agent/workflow, prompt/payload, enabled flag.

**6. Outputs**
Persisted `scheduled_jobs` row, spawned `tasks` at trigger times, next-run timestamp updates.

**7. Expected Workflow**
1. User creates cron job in Dashboard (`Section 7.3`) or CLI (`L4`).
2. Scheduler validates cron expression and computes `next_run_at`.
3. At due time, scheduler atomically records run, triggers task/workflow, and updates `next_run_at`.

**8. System Components & Interactions**
Scheduler, Database (`scheduled_jobs`), Agent Runtime (`A1`), Workflows (`M6`), Control Dashboard (`H1`).

**9. Data Requirements**
`scheduled_jobs` (job_id, name, cron_expr, timezone, target_type, target_id, enabled, next_run_at, last_run_at, misfire_policy); owned by Automation/Scheduler.

**10. Permissions & Security**
Cron jobs execute under an explicit agent permission profile (`I1`); any `High`-risk action pauses in `AWAITING_APPROVAL` and sends `H8` notification.

**11. Error Handling & Edge Cases**
- Invalid cron expression: reject at creation with validation error.
- Duplicate trigger on restart: prevented by atomic `last_run_at`/`next_run_at` update (`F7`).

**12. Dependencies**
Hard: `F2`, `F7`. Optional: `M6`, `H8`.

**13. Constraints & Limitations**
Must not rely solely on in-memory timers (`Part IV 4.6`).

**14. Acceptance Criteria**
- `AC-F1-001`: Given a valid enabled cron job, when its scheduled time is reached, then the scheduler enqueues the target task once and updates `next_run_at` in SQLite.
- `AC-F1-002`: Given an invalid cron expression, when a user attempts to save the job, then the backend rejects it with a clear validation error.

**15. Verification Method**
Unit Test (`AC-F1-002`), Integration Test (`AC-F1-001`).

**16. Open Decisions**
- `PROPOSED`: Default misfire policy when Craftoria was offline during a scheduled slot (skip vs. run-once).

---

#### F2 — One-Time & Recurring Jobs

**1. Overview**
Unified job scheduling supporting both single-execution future/delayed jobs (`one_time`) and repeating interval/cron jobs (`recurring`).

**2. Objective**
Covers both ad-hoc deferred tasks and continuous schedules in one subsystem.

**3. User Stories**
- As a user, I want to schedule a one-time task for later tonight as well as recurring daily jobs, so that both ad-hoc and routine automation are supported.

**4. Functional Requirements**
- `FR-F2-001`: `one_time` jobs shall execute at the configured timestamp and automatically transition to `completed`/`disabled` afterward.
- `FR-F2-002`: `recurring` jobs shall compute and persist the next trigger time after each run until disabled or deleted.

**5. Inputs**
Job type (`one_time` / `recurring`), run_at timestamp or interval/cron, target action.

**6. Outputs**
Persisted job state and triggered `tasks`.

**7. Expected Workflow**
1. Job persisted in `scheduled_jobs` (`F7`).
2. Scheduler wakes on due timestamp.
3. Dispatches target task; marks `one_time` done or schedules next `recurring` run.

**8. System Components & Interactions**
Scheduler, Database (`scheduled_jobs`), Persistent Job State (`F7`).

**9. Data Requirements**
`job_type` (`one_time` | `recurring`) and `run_at` / `schedule_spec` in `scheduled_jobs`.

**10. Permissions & Security**
Bound by `I1`–`I3` permissions at execution time.

**11. Error Handling & Edge Cases**
- `one_time` timestamp in the past: reject or execute immediately per explicit flag (`PROPOSED`).

**12. Dependencies**
Hard: `F7`.

**13. Constraints & Limitations**
Persisted in SQLite (`F7`), never volatile memory alone.

**14. Acceptance Criteria**
- `AC-F2-001`: Given a `one_time` job scheduled for a future timestamp, when that time passes and it executes, then it runs exactly once and does not re-trigger.

**15. Verification Method**
Integration Test (`AC-F2-001`).

**16. Open Decisions**
- `CONFIRMED`: Both one-time and recurring jobs supported.

---

#### F3 — Background Tasks

**1. Overview**
Asynchronous execution of agent tasks in Tokio background workers completely independent of active browser tabs or World View (`Section 1.2 #4`).

**2. Objective**
Ensures users can start long-running work and walk away without babysitting the UI.

**3. User Stories**
- As a user, I want tasks to keep running after I close World View or my browser, so that long operations complete uninterrupted.

**4. Functional Requirements**
- `FR-F3-001`: All agent tasks shall execute in backend Tokio workers detached from client HTTP/WebSocket lifetimes.
- `FR-F3-002`: Disconnecting all WebSocket clients shall not cancel, pause, or degrade running tasks.

**5. Inputs**
Submitted task request (`A1`, `F1`, `F5`, `M5`, `M6`).

**6. Outputs**
Persisted `tasks` progress (`K7`), `artifacts` (`G5`), and `H8` notifications upon completion/approval needed.

**7. Expected Workflow**
1. Client submits task -> backend returns `task_id` immediately.
2. Tokio worker executes task in background.
3. Client disconnects; worker continues and commits result to SQLite.
4. Client reconnects -> retrieves final status and artifacts.

**8. System Components & Interactions**
Agent Runtime, Tokio Runtime, Database (`K7`), Notifications (`H8`), WebSocket (`H4`).

**9. Data Requirements**
`tasks` and `task_events` persisted in SQLite (`K7`).

**10. Permissions & Security**
Background tasks requiring `I3` approval pause cleanly (`AWAITING_APPROVAL`) and notify the user (`H8`).

**11. Error Handling & Edge Cases**
- Server restart mid-task: handled by `K6` (Task Recovery).

**12. Dependencies**
Hard: `A1`, `K7`. Optional: `H8`, `K6`.

**13. Constraints & Limitations**
Must never block on World View or frontend acknowledgments (`Section 2.3`).

**14. Acceptance Criteria**
- `AC-F3-001`: Given a running multi-step agent task, when all browser/WebSocket clients disconnect, then the backend completes the task, persists `COMPLETED` in SQLite, and stores any generated artifacts.

**15. Verification Method**
End-to-End Test (`AC-F3-001`), Integration Test (`AC-F3-001`).

**16. Open Decisions**
- `CONFIRMED`: Core product principle (`Section 1.2 #4`, `Section 10.2`).

---

#### F4 — Event Hooks

**1. Overview**
Internal event-driven automation rules triggering configured actions or workflows when specific Craftoria platform events occur.

**2. Objective**
Enables reactive automation (e.g., notify or run a follow-up workflow when a task fails or finishes).

**3. User Stories**
- As a user, I want to configure hooks that run a workflow or send an alert whenever a specific event occurs, so that Craftoria reacts automatically.

**4. Functional Requirements**
- `FR-F4-001`: Users shall be able to register hooks matching `event_type` (`Section 5.4`) and optional filter conditions.
- `FR-F4-002`: The Event Bus shall evaluate matching hooks asynchronously and enforce recursion/depth guards to prevent infinite hook loops.

**5. Inputs**
Internal `Section 5.4` events, hook rule definitions.

**6. Outputs**
Triggered target task/workflow/notification and hook execution log.

**7. Expected Workflow**
1. Component emits event (`event_id`, `event_type`, `causation_id`).
2. Hook dispatcher matches enabled hook rules.
3. Checks loop-depth against `causation_id` chain.
4. Enqueues target action.

**8. System Components & Interactions**
Event System (`Section 5.4`), Scheduler/Automation, Workflows (`M6`), Notifications (`H8`).

**9. Data Requirements**
Hook definitions (hook_id, event_type, filter_expr, action_type, target_id, enabled) persisted in SQLite.

**10. Permissions & Security**
Hook actions run under configured `I1` permission profiles and cannot bypass `I3`.

**11. Error Handling & Edge Cases**
- Recursive loop detected: abort hook chain and log error (`K3`).

**12. Dependencies**
Hard: `Section 5.4` Event System. Optional: `M6`, `H8`.

**13. Constraints & Limitations**
Must never block the primary event emitter.

**14. Acceptance Criteria**
- `AC-F4-001`: Given an enabled hook listening for `task.failed`, when a task transitions to `FAILED`, then the hook triggers its configured target action once.
- `AC-F4-002`: Given a misconfigured hook whose target action emits the same triggering event, when triggered, then the recursion guard halts the chain at the configured depth limit.

**15. Verification Method**
Integration Test (`AC-F4-001`, `AC-F4-002`).

**16. Open Decisions**
- `OPEN DECISION`: Max hook chain depth (`PROPOSED`: default 3).

---

#### F5 — Webhooks

**1. Overview**
Authenticated HTTP endpoints on the Axum API Gateway allowing external systems to trigger Craftoria workflows or tasks.

**2. Objective**
Connects external tools (Git hosts, CI/CD, monitoring) into Craftoria automation.

**3. User Stories**
- As a developer, I want GitHub or CI webhooks to trigger a Craftoria review workflow, so that external events start agent automation automatically.

**4. Functional Requirements**
- `FR-F5-001`: Users shall be able to create named webhook endpoints mapped to a target task/workflow with a unique secret (`I4`).
- `FR-F5-002`: Incoming webhook requests shall verify signature/token authentication (`I8`), enforce rate limiting (`Section 6.2`), and return `202 Accepted` on valid enqueue.

**5. Inputs**
External HTTP POST payload, authentication header/HMAC signature, webhook route ID.

**6. Outputs**
Enqueued task/workflow run ID, HTTP status response, `I7` audit / `K2` log.

**7. Expected Workflow**
1. External system POSTs to `/webhooks/{id}`.
2. Axum gateway verifies rate limit and signature/token (`I8`, `I4`).
3. Payload tagged as untrusted (`I10`) and passed to target workflow/task.
4. Returns `202 Accepted`.

**8. System Components & Interactions**
API Server (`H3`), Security (`I4`, `I8`, `I10`), Workflows (`M6`), Agent Runtime (`A1`).

**9. Data Requirements**
Webhook configs (webhook_id, target_type, target_id, secret_ref, enabled) in SQLite.

**10. Permissions & Security**
Unauthenticated/invalid-signature requests rejected (`401`/`403`) and logged (`I7`); payloads isolated per `I10`.

**11. Error Handling & Edge Cases**
- Oversized payload or rate-limit exceeded: return `413` / `429`.

**12. Dependencies**
Hard: `H3`, `I4`, `I8`, `I10`. Optional: `M6`.

**13. Constraints & Limitations**
Requires network reachability (typical for self-hosted cloud VPS deployments).

**14. Acceptance Criteria**
- `AC-F5-001`: Given a configured webhook with a valid HMAC/token signature, when an external POST arrives, then the gateway verifies the signature, enqueues the target workflow, and returns `202`.
- `AC-F5-002`: Given an invalid or missing signature, when a POST arrives at a webhook endpoint, then the gateway rejects it with `401`/`403` and logs an audit event (`I7`).

**15. Verification Method**
Integration Test (`AC-F5-001`), Security Test (`AC-F5-002`).

**16. Open Decisions**
- `PROPOSED`: Support both bearer token and HMAC-SHA256 signature verification.

---

#### F6 — Heartbeat

**1. Overview**
Periodic agent check-in routine waking on a configured interval to inspect pending goals/conditions and act only when needed.

**2. Objective**
Enables proactive monitoring and maintenance without wasting tokens on full reasoning loops when nothing has changed.

**3. User Stories**
- As a user, I want an agent to periodically check my goal queue or watched workspace conditions, so that pending follow-ups are handled proactively.

**4. Functional Requirements**
- `FR-F6-001`: Users shall be able to enable and configure heartbeat intervals and check scopes per agent.
- `FR-F6-002`: Heartbeat ticks shall respect `W42` (Compute Budget) and skip LLM calls when deterministic pre-checks show no pending work (`PROPOSED`).

**5. Inputs**
Heartbeat schedule, `M2` pending goals, watched conditions, `W42` budget status.

**6. Outputs**
No-op heartbeat log or newly created/resumed task.

**7. Expected Workflow**
1. Scheduler fires heartbeat tick.
2. Checks `W42` budget and pending conditions.
3. If actionable, spawns/updates task; otherwise logs clean no-op.

**8. System Components & Interactions**
Scheduler (`F2`), Goal Management (`M2`), Compute Budget (`W42`), Agent Runtime (`A1`).

**9. Data Requirements**
Heartbeat config and `last_heartbeat_at` stored per agent or job.

**10. Permissions & Security**
Executes strictly under the agent's `I1` permission profile.

**11. Error Handling & Edge Cases**
- Previous heartbeat still running: skip overlapping tick to prevent pile-up.

**12. Dependencies**
Hard: `F2`, `F7`, `W42`. Optional: `M2`.

**13. Constraints & Limitations**
Must avoid unnecessary token burn when idle.

**14. Acceptance Criteria**
- `AC-F6-001`: Given an agent with Heartbeat enabled and an exhausted `W42` Compute Budget, when a heartbeat tick fires, then no AI provider call is made and a budget-paused notice is logged.

**15. Verification Method**
Integration Test (`AC-F6-001`).

**16. Open Decisions**
- `OPEN DECISION`: Default heartbeat interval and deterministic pre-check hook format.

---

#### F7 — Persistent Job State

**1. Overview**
Durable SQLite persistence of all scheduled jobs, background runs, trigger timestamps, and execution checkpoints.

**2. Objective**
Prevents lost schedules, missed state, or duplicate runs across restarts (`Section 5.1`, `Section 10.2`).

**3. User Stories**
- As an operator, I want scheduled jobs and their run states stored in SQLite, so that restarting Docker or the backend never loses my automation schedule.

**4. Functional Requirements**
- `FR-F7-001`: All `scheduled_jobs` definitions, `last_run_at`, `next_run_at`, and active job states shall be persisted transactionally in SQLite.
- `FR-F7-002`: On startup, the scheduler shall reconcile persisted jobs without triggering duplicate runs for already-completed slots.

**5. Inputs**
Job mutations, scheduler tick transitions, startup recovery scan.

**6. Outputs**
Consistent `scheduled_jobs` state in SQLite.

**7. Expected Workflow**
1. Scheduler locks/updates `scheduled_jobs` row in an atomic SQLite transaction before launching task.
2. On restart, reads `scheduled_jobs` and reconciles `next_run_at`.

**8. System Components & Interactions**
Scheduler, Database (`scheduled_jobs`), Task Recovery (`K6`), Backup & Restore (`M9`).

**9. Data Requirements**
`scheduled_jobs` table in SQLite WAL mode.

**10. Permissions & Security**
Included in `M9` backup policy (`Section 12.3`).

**11. Error Handling & Edge Cases**
- DB lock contention: retry transaction cleanly without duplicating trigger.

**12. Dependencies**
Hard: `Section 5.1` SQLite, `K6`.

**13. Constraints & Limitations**
In-memory-only job timers are prohibited (`Part IV 4.6`).

**14. Acceptance Criteria**
- `AC-F7-001`: Given a scheduled job persisted in SQLite, when the backend restarts (or Docker container is replaced with persistent volume), then the job and its `next_run_at` remain intact and execute on schedule.

**15. Verification Method**
Integration Test (`AC-F7-001`), End-to-End Test (`Section 10.2` Docker volume check).

**16. Open Decisions**
- `CONFIRMED`: Persistent job state in SQLite (`Section 5.1`).

---

#### F8 — Retry Mechanism

**1. Overview**
Bounded, configurable retry logic with exponential backoff for transient provider, network, or tool failures (`Section 4.3`).

**2. Objective**
Recovers automatically from temporary external glitches without manual re-runs.

**3. User Stories**
- As a user, I want transient API rate limits or network hiccups to retry automatically, so that background tasks don't fail unnecessarily.

**4. Functional Requirements**
- `FR-F8-001`: Retry policies shall classify errors into retryable (timeout, 429, 5xx, transient network) vs. non-retryable (auth failure, permission denied, invalid args).
- `FR-F8-002`: Retries shall enforce a bounded max attempt count and exponential backoff delay.

**5. Inputs**
Error classification, retry policy config (max_attempts, base_delay, max_delay).

**6. Outputs**
Retry attempt logs (`K2`, `K3`), delayed re-execution, or escalation to `A7` (Fallback) / `FAILED`.

**7. Expected Workflow**
1. Operation fails with error.
2. Classifier checks retryability and remaining attempts.
3. Sleeps for backoff duration (respecting cancellation `M4`), then retries.
4. If exhausted, triggers `A7` or marks `FAILED`.

**8. System Components & Interactions**
Agent Runtime, Provider Router (`A6`, `A7`), Scheduler, Error Tracking (`K3`).

**9. Data Requirements**
`attempt_count` persisted in `tasks` / `scheduled_jobs` / `task_events`.

**10. Permissions & Security**
Non-idempotent destructive actions must not auto-retry blindly (`Section 4.3`).

**11. Error Handling & Edge Cases**
- Task cancelled during backoff sleep: abort immediately without retrying.

**12. Dependencies**
Hard: `K3`. Optional: `A7`, `M4`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for default max retry count and backoff parameters.

**14. Acceptance Criteria**
- `AC-F8-001`: Given a transient HTTP 503 error followed by HTTP 200 on attempt 2, when Retry Mechanism is active, then it waits per backoff policy, retries, and succeeds within the attempt bound.
- `AC-F8-002`: Given a non-retryable `403 Permission Denied` error, when evaluated, then it fails immediately without retrying.

**15. Verification Method**
Unit Test (`AC-F8-001`, `AC-F8-002`).

**16. Open Decisions**
- `OPEN DECISION`: Default retry count and backoff timings (`PROPOSED`: 3 attempts, exponential backoff with jitter).

---

#### F9 — Pause & Resume

**1. Overview**
Ability to pause an active task or scheduled job into `PAUSED` state and resume it later from its persisted checkpoint.

**2. Objective**
Gives users control to halt work temporarily without losing progress.

**3. User Stories**
- As a user, I want to pause an active agent task from Quick Control or Dashboard and resume it later, so that I can inspect changes or free resources temporarily.

**4. Functional Requirements**
- `FR-F9-001`: Users shall be able to pause a `RUNNING` task/job and resume a `PAUSED` task/job via Quick Control (`Section 7.2`), Dashboard (`H1`), or CLI (`L4`).
- `FR-F9-002`: Resuming shall continue from the persisted execution state (`K7`) without restarting from zero.

**5. Inputs**
Pause or resume command with `task_id` or `job_id`.

**6. Outputs**
Updated `PAUSED` / `RUNNING` state in SQLite, WebSocket notification (`H4`), and World Event Adapter update.

**7. Expected Workflow**
1. User clicks Pause.
2. Runtime finishes or safely interrupts current step, saves state (`K7`), sets `PAUSED`.
3. Later, user clicks Resume -> runtime reloads state and continues `A1` loop.

**8. System Components & Interactions**
Agent Lifecycle (`E7`), Persistent Task State (`K7`), Session Steering (`M4`), Quick Control (`Section 7.2`), Dashboard (`H1`).

**9. Data Requirements**
`status = PAUSED` and checkpoint cursor in `tasks` / `scheduled_jobs`.

**10. Permissions & Security**
Authenticated owner/devices only (`I8`, `I9`).

**11. Error Handling & Edge Cases**
- Pausing an already completed/failed task: return clear state-conflict notice.

**12. Dependencies**
Hard: `E7`, `K7`. Optional: `M4`, `G7`.

**13. Constraints & Limitations**
In-flight atomic file writes must complete or roll back cleanly before entering `PAUSED`.

**14. Acceptance Criteria**
- `AC-F9-001`: Given a `RUNNING` multi-step task, when the user pauses it and later resumes it, then execution halts at `PAUSED` and resumes from the saved step without re-running completed steps.

**15. Verification Method**
Integration Test (`AC-F9-001`), End-to-End Test (`AC-F9-001`).

**16. Open Decisions**
- `CONFIRMED`: Pause/resume supported where applicable (`Section 4.2`, `Section 7.2`).

---

### G. Workspace & File Operations

#### G1 — Workspace Management

**1. Overview**
Management of user-configured project workspaces (`workspaces`), binding project directories, artifact storage, project memory (`B3`), and isolation boundaries (`I6`).

**2. Objective**
Organizes projects cleanly and establishes explicit filesystem roots for safe agent execution.

**3. User Stories**
- As a user, I want to register and switch between project workspaces in the Dashboard, so that agents operate only inside the selected project directory.

**4. Functional Requirements**
- `FR-G1-001`: Users shall be able to create, list, inspect, update, and remove workspace registrations (`workspaces` entity) in Control Dashboard and CLI.
- `FR-G1-002`: Each workspace shall define a canonical root directory path verified for existence and permissions.

**5. Inputs**
Workspace name, root filesystem path, optional description/default permission profile.

**6. Outputs**
Persisted `workspaces` row, updated active workspace context, optional `W41` world representation.

**7. Expected Workflow**
1. User registers a workspace path (`Section 12.1`).
2. Backend canonicalizes path and stores in SQLite `workspaces`.
3. Sessions/agents bind to `workspace_id` for `I6` enforcement and `B3` memory scoping.

**8. System Components & Interactions**
Workspace Manager, Database (`workspaces`), Project Memory (`B3`), Workspace Isolation (`I6`), World Workspace (`W41`).

**9. Data Requirements**
`workspaces` (workspace_id, name, root_path, default_profile_id, created_at); owned by Agent/Workspace domain.

**10. Permissions & Security**
Removing a workspace registration from Craftoria must **not** delete project files on disk by default (`PROPOSED`).

**11. Error Handling & Edge Cases**
- Non-existent or inaccessible root path: reject registration or mark workspace unavailable with clear diagnostic.

**12. Dependencies**
Hard: `I6`. Optional: `B3`, `G2`–`G8`, `W41`.

**13. Constraints & Limitations**
In Docker deployment (`Section 12.1`), workspaces must map to mounted persistent volumes.

**14. Acceptance Criteria**
- `AC-G1-001`: Given a valid directory path, when a user creates a workspace, then it is persisted in SQLite, survives restart, and serves as the `I6` boundary for linked sessions.

**15. Verification Method**
Integration Test (`AC-G1-001`).

**16. Open Decisions**
- `CONFIRMED`: Workspaces reside in user-configured locations (`Section 12.1`).

---

#### G2 — File Read, Write & Edit

**1. Overview**
Core file inspection, creation, and targeted modification operations performed by agents inside a workspace.

**2. Objective**
Enables real code editing, config updates, and document authoring.

**3. User Stories**
- As an agent, I want to read, create, and edit files in the active workspace, so that I can implement changes requested by the user.

**4. Functional Requirements**
- `FR-G2-001`: File operations shall execute through `D2` (Filesystem Tools) strictly within `I6` workspace boundaries.
- `FR-G2-002`: Write/edit operations shall support UTF-8 text files and trigger `G7` (Automatic Checkpoint) before modifying existing files.

**5. Inputs**
Target relative/canonical path, read range or write/edit payload, `workspace_id`.

**6. Outputs**
File contents or write/edit confirmation, `G7` checkpoint, `D11` execution log.

**7. Expected Workflow**
1. Agent invokes read/write/edit tool (`D2`).
2. Backend verifies `I6` boundary and `D9`/`I3` permission.
3. For edits/overwrites, creates `G7` checkpoint.
4. Writes changes atomically and returns diff/status.

**8. System Components & Interactions**
Workspace Manager, Filesystem Tools (`D2`), Patch Management (`G3`), Automatic Checkpoint (`G7`), Security (`I6`).

**9. Data Requirements**
Files on workspace filesystem; execution logs in `tool_executions`.

**10. Permissions & Security**
Strictly confined to `I6` workspace boundaries; secrets in `.env`/keyfiles guarded per `I4`/`I1` (`PROPOSED`).

**11. Error Handling & Edge Cases**
- Concurrent edit conflict or missing target string: abort edit cleanly without partial file corruption.

**12. Dependencies**
Hard: `G1`, `D2`, `I6`. Optional: `G3`, `G7`.

**13. Constraints & Limitations**
Binary files require specialized tools (`J1`/`J7`), not raw text edit.

**14. Acceptance Criteria**
- `AC-G2-001`: Given an existing file in a workspace, when an agent edits a target block with permission, then a `G7` checkpoint is created and only the intended target block is updated.

**15. Verification Method**
Integration Test (`AC-G2-001`).

**16. Open Decisions**
- `PROPOSED`: Atomic temp-file-and-rename writes to prevent partial-write corruption.

---

#### G3 — Patch Management

**1. Overview**
Structured representation, validation, preview, and atomic application of file diffs/patches.

**2. Objective**
Makes multi-line or multi-file edits reviewable, verifiable, and cleanly reversible.

**3. User Stories**
- As a user, I want agent file changes represented as structured patches, so that I can review diffs before approving or rolling back.

**4. Functional Requirements**
- `FR-G3-001`: The system shall validate patch hunks against current file content before applying.
- `FR-G3-002`: Patch application shall be atomic per patch set (if validation fails on a hunk, no partial corrupt state is left behind).

**5. Inputs**
Unified/structured patch payload, target workspace path.

**6. Outputs**
Applied file changes, patch summary/diff preview, or structured hunk-mismatch error.

**7. Expected Workflow**
1. Agent or system produces patch.
2. Validator checks target files and `I6` boundaries.
3. If `I3` approval required, displays diff preview to user.
4. Applies patch atomically after `G7` checkpoint.

**8. System Components & Interactions**
Workspace Manager, File Read/Write/Edit (`G2`), Automatic Checkpoint (`G7`), Rollback (`G8`), Approval System (`I3`).

**9. Data Requirements**
Patch diff payloads stored in checkpoints/task logs (`PROPOSED`).

**10. Permissions & Security**
All target paths in a patch must pass `I6` workspace isolation before any hunk is applied.

**11. Error Handling & Edge Cases**
- Context mismatch (file modified externally): reject patch cleanly and report line mismatch.

**12. Dependencies**
Hard: `G1`, `G2`, `I6`. Optional: `G7`, `G8`, `I3`.

**13. Constraints & Limitations**
Text-based diffs only.

**14. Acceptance Criteria**
- `AC-G3-001`: Given a multi-file patch where file 2 has a hunk mismatch, when patch application runs, then validation fails before modifying file 1 or file 2.

**15. Verification Method**
Unit Test (`AC-G3-001`), Integration Test (`AC-G3-001`).

**16. Open Decisions**
- `PROPOSED`: Unified diff format as standard patch representation.

---

#### G4 — Git Integration

**1. Overview**
Workspace-scoped Git operations for inspecting status, diffs, and commit history, managing branches, staging, and creating commits.

**2. Objective**
Integrates agent coding workflows with standard Git version control safety.

**3. User Stories**
- As a developer, I want agents to inspect Git diffs and create local commits on feature branches, while requiring my approval before any remote push.

**4. Functional Requirements**
- `FR-G4-001`: Git integration shall support status, diff, log, branch inspection/creation, stage, and commit within `I6` workspace boundaries.
- `FR-G4-002`: Remote-mutating or destructive Git commands (push, force-push, reset --hard, branch delete) shall require `I3` approval or be denied per `I2`/`Section 4.4`.

**5. Inputs**
Git operation command, workspace path, commit message/branch name.

**6. Outputs**
Structured Git status/diff/log output, commit hash, `D11` execution log.

**7. Expected Workflow**
1. Agent invokes Git operation.
2. Backend checks `I6` repo boundary and risk tier (`Section 4.4`).
3. Executes Git command/library within workspace; scrubs any credential URLs (`I4`).
4. Returns structured output.

**8. System Components & Interactions**
Workspace Manager (`G1`), Security (`I3`, `I4`, `I6`), Process Management (`D4`), Control Dashboard (`H1`).

**9. Data Requirements**
Operates on workspace `.git` repository; logs actions in `tool_executions`.

**10. Permissions & Security**
Never expose Git credentials/tokens in logs (`I4`); remote push requires `I3` approval.

**11. Error Handling & Edge Cases**
- Workspace is not a Git repository: return clean structured notice (`not a git repository`).
- Merge conflict: surface conflicting file list without auto-discarding user work.

**12. Dependencies**
Hard: `G1`, `I6`, `I3`, `I4`.

**13. Constraints & Limitations**
Requires `git` binary or Git library support in runtime environment.

**14. Acceptance Criteria**
- `AC-G4-001`: Given a Git-initialized workspace, when an agent stages changes and commits on a local branch with permission, then a valid commit is created and logged.
- `AC-G4-002`: Given an agent attempting `git push --force`, when evaluated by `I3`, then execution is blocked or paused at `AWAITING_APPROVAL`.

**15. Verification Method**
Integration Test (`AC-G4-001`), Security Test (`AC-G4-002`).

**16. Open Decisions**
- `PROPOSED`: Shell out to `git` CLI under `D4`/`I5` vs. `git2` Rust crate.

---

#### G5 — Artifact Management

**1. Overview**
Dedicated storage, indexing, preview, and retrieval system (`artifacts` entity) for deliverables produced by agent tasks.

**2. Objective**
Provides a single reliable home for all task outputs independent of World View (`Section 2.4`, `Section 5.3`).

**3. User Stories**
- As a user, I want all reports, code bundles, and generated images saved as organized artifacts in the Dashboard, so that I can inspect or download them anytime.

**4. Functional Requirements**
- `FR-G5-001`: Task deliverables shall be registered in `artifacts` in SQLite linked to `task_id`, `session_id`, and `workspace_id` (`Section 5.2`).
- `FR-G5-002`: Users shall be able to list, preview, and download artifacts from Control Dashboard (`Section 7.3`) even if World View is never opened.

**5. Inputs**
Generated file path/content, `task_id`, media type, title/description.

**6. Outputs**
Persisted `artifacts` row, stored file in Artifact Storage, `artifact.created` event (consumable by `W40`).

**7. Expected Workflow**
1. Task produces deliverable file (`A1`, `E8`, `J3`).
2. Artifact Manager stores/indexes file under Artifact Storage (`Section 5.3`) and commits `artifacts` row.
3. Emits event for Dashboard and `W40` (World Artifact).

**8. System Components & Interactions**
Artifact Storage (`Section 5.3`), Database (`artifacts`), Control Dashboard (`H1`), World Artifact (`W40`), Backup (`M9`).

**9. Data Requirements**
`artifacts` (artifact_id, task_id, workspace_id, filename, mime_type, size_bytes, storage_path, checksum, created_at); owned by Artifact Storage (`Section 5.3`).

**10. Permissions & Security**
Authenticated download only (`I8`); sanitize filenames to prevent path traversal on download/storage.

**11. Error Handling & Edge Cases**
- File missing on disk when user requests download: return clean `404` / integrity warning.

**12. Dependencies**
Hard: `K7`, `I8`. Optional: `G1`, `W40`, `M9`.

**13. Constraints & Limitations**
Included in `M9` backup policy (`Section 12.3`).

**14. Acceptance Criteria**
- `AC-G5-001`: Given a task that generates a report file, when the task completes, then an `artifacts` record exists in SQLite and the file is downloadable from Control Dashboard without opening World View.

**15. Verification Method**
Integration Test (`AC-G5-001`), End-to-End Test (`AC-G5-001`).

**16. Open Decisions**
- `CONFIRMED`: Artifact Storage is the authoritative owner of deliverable files (`Section 5.3`).

---

#### G6 — File Context References

**1. Overview**
Explicit attachment/referencing of workspace files, folders, or line ranges into prompts and tasks.

**2. Objective**
Gives agents exact, unambiguous context without requiring full-workspace discovery.

**3. User Stories**
- As a user, I want to attach specific files or line ranges in Chat, so that the agent focuses immediately on the exact code I mean.

**4. Functional Requirements**
- `FR-G6-001`: Users and agents shall be able to attach workspace file paths (with optional line ranges) to messages/tasks.
- `FR-G6-002`: Referenced paths shall be validated against `I6` (Workspace Isolation) before reading into `A4` (Context Management).

**5. Inputs**
File path(s), optional `(start_line, end_line)`, `workspace_id`.

**6. Outputs**
Bounded file content injected into `A4` and recorded reference metadata in `messages` (`A10`).

**7. Expected Workflow**
1. User selects file(s) in `H2` Chat or task form.
2. Backend validates `I6` boundary and reads bounded slice.
3. Injects into `A4` context for the turn.

**8. System Components & Interactions**
Chat Interface (`H2`), Context Management (`A4`), Filesystem Tools (`D2`), Workspace Isolation (`I6`).

**9. Data Requirements**
Reference metadata stored with `messages` / `tasks`.

**10. Permissions & Security**
Paths outside active `I6` workspace are rejected.

**11. Error Handling & Edge Cases**
- Referenced file deleted or oversized: return clear warning and handle truncation per `A4`.

**12. Dependencies**
Hard: `G1`, `I6`, `A4`.

**13. Constraints & Limitations**
Subject to `A4` token budget.

**14. Acceptance Criteria**
- `AC-G6-001`: Given a user attaching `src/main.rs` lines 1–50 in Chat, when the turn executes, then those exact lines are included in `A4` context and paths outside the workspace are rejected.

**15. Verification Method**
Integration Test (`AC-G6-001`), Security Test (`I6` boundary).

**16. Open Decisions**
- `PROPOSED`: UI autocomplete picker for workspace files in `H2`.

---

#### G7 — Automatic Checkpoint

**1. Overview**
Automated pre-operation snapshots created before destructive or multi-file agent edits (`Section 6.1 #7`).

**2. Objective**
Enables safe, reliable recovery (`G8`) if an autonomous task produces unwanted workspace changes.

**3. User Stories**
- As a user, I want Craftoria to automatically snapshot modified files before an agent edits them, so that I can easily undo mistakes.

**4. Functional Requirements**
- `FR-G7-001`: Before executing file modifications (`G2`, `G3`) or designated task phases, the system shall capture a recoverable checkpoint keyed to `task_id` and `workspace_id`.
- `FR-G7-002`: Checkpoints shall persist across restarts until pruned by retention policy.

**5. Inputs**
Target file paths, `task_id`, `workspace_id`.

**6. Outputs**
Persisted checkpoint metadata and pre-edit file snapshots.

**7. Expected Workflow**
1. Agent initiates file edit/delete.
2. Checkpoint service captures prior file state (or marks newly created file for removal on rollback).
3. Proceeds with edit and records checkpoint ID in `task_events`.

**8. System Components & Interactions**
Workspace Manager, File Read/Write/Edit (`G2`), Patch Management (`G3`), Rollback (`G8`).

**9. Data Requirements**
Checkpoint metadata (checkpoint_id, task_id, workspace_id, affected_paths, created_at) + snapshot storage.

**10. Permissions & Security**
Checkpoints must respect `I6` workspace boundaries and never leak into other workspaces.

**11. Error Handling & Edge Cases**
- Snapshot creation fails (e.g., disk full): abort destructive edit before modifying target files (`PROPOSED`).

**12. Dependencies**
Hard: `G1`, `G2`. Optional: `G8`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for checkpoint retention count/disk budget.

**14. Acceptance Criteria**
- `AC-G7-001`: Given a file `config.toml` in a workspace, when an agent modifies it via `G2`, then a pre-edit checkpoint is persisted before the new content is written.

**15. Verification Method**
Integration Test (`AC-G7-001`).

**16. Open Decisions**
- `OPEN DECISION`: Retention limit per workspace (`PROPOSED`: last N checkpoints or max disk quota).

---

#### G8 — Rollback

**1. Overview**
Restores supported workspace files/resources to a selected `G7` checkpoint.

**2. Objective**
Provides fast, reliable recovery from unwanted edits or failed tasks (`Section 6.1 #7`).

**3. User Stories**
- As a user, I want to roll back a task's file changes to its pre-task checkpoint from the Dashboard, so that I can undo bad edits cleanly.

**4. Functional Requirements**
- `FR-G8-001`: Users shall be able to preview affected files and restore a workspace to a selected `G7` checkpoint.
- `FR-G8-002`: Every rollback shall be recorded in `I7` (Audit Logs) / `K2` (Structured Logs).

**5. Inputs**
Target `checkpoint_id`, user confirmation (`I3` if overwriting post-checkpoint manual edits).

**6. Outputs**
Restored files on disk, rollback event, audit log (`I7`).

**7. Expected Workflow**
1. User selects checkpoint in Dashboard/task view.
2. System checks for post-checkpoint external edits and prompts confirmation if found (`PROPOSED`).
3. Restores pre-edit file states (and removes files created after checkpoint) atomically.

**8. System Components & Interactions**
Workspace Manager, Automatic Checkpoint (`G7`), Control Dashboard (`H1`), Audit Logs (`I7`).

**9. Data Requirements**
Reads `G7` checkpoint records; logs rollback action in `audit_logs` / `task_events`.

**10. Permissions & Security**
Authenticated owner only (`I8`, `I9`); confined to `I6` workspace.

**11. Error Handling & Edge Cases**
- Missing/corrupted checkpoint data: abort without partial restore and return clear error.

**12. Dependencies**
Hard: `G7`, `I6`, `I7`.

**13. Constraints & Limitations**
Cannot roll back external side effects already sent outside Craftoria (e.g., external HTTP requests or pushed Git commits).

**14. Acceptance Criteria**
- `AC-G8-001`: Given a file modified by an agent after a `G7` checkpoint, when the user triggers Rollback to that checkpoint, then the file content on disk matches its exact pre-edit state and the rollback is logged.

**15. Verification Method**
Integration Test (`AC-G8-001`).

**16. Open Decisions**
- `PROPOSED`: Warn user if manual edits occurred after the target checkpoint.

---

### H. Communication & Gateway

#### H1 — Web UI

**1. Overview**
Browser-based Svelte 5 + TypeScript + PixiJS client serving World View, Quick Control Popup, and Control Dashboard (`Section 7`).

**2. Objective**
Provides Craftoria's unified visual and operational interface across desktop and small screens (`Section 7.5`).

**3. User Stories**
- As a user, I want to open Craftoria in my browser to view the 2D world and switch anytime to the full Control Dashboard, so that I have both visual engagement and full operational control.

**4. Functional Requirements**
- `FR-H1-001`: Opening Craftoria by default shall present World View (`Section 7.1`) with Quick Control (`Section 7.2`) and direct navigation to Control Dashboard (`Section 7.3`).
- `FR-H1-002`: Control Dashboard shall remain directly accessible (e.g., via route/shortcut) without requiring PixiJS World View rendering (`Section 7.5`).
- `FR-H1-003`: Web UI shall open and remain navigable even when no AI provider is configured or reachable (`Section 1.2 #10`).

**5. Inputs**
User browser interactions, HTTP API responses, WebSocket events (`H4`).

**6. Outputs**
Rendered Svelte 5 views, PixiJS canvas, API/WebSocket commands to `H3`.

**7. Expected Workflow**
1. Browser loads Svelte 5 app.
2. Authenticates session (`I8`) if required (e.g., VPS mode).
3. Connects WebSocket (`H4`) and renders World View or Control Dashboard.

**8. System Components & Interactions**
Presentation Layer (`apps/web`), Centralized Gateway (`H3`), WebSocket (`H4`).

**9. Data Requirements**
Client-side reactive UI state synchronized with backend authoritative state.

**10. Permissions & Security**
Never executes agent runtime locally (`Section 2.3`); must obey `I8` auth on protected instances.

**11. Error Handling & Edge Cases**
- Backend unreachable or WebSocket dropped: display clear connection status banner and auto-reconnect.

**12. Dependencies**
Hard: `H3`, `H4`. Optional: PixiJS World assets (`Section 9`).

**13. Constraints & Limitations**
Must be tested on both desktop and small-screen responsive layouts (`Section 7.5`).

**14. Acceptance Criteria**
- `AC-H1-001`: Given a running Craftoria backend with no AI provider configured, when the user opens Web UI, then World View and Control Dashboard render cleanly without crashing (`Section 10.2`).
- `AC-H1-002`: Given a user navigating directly to Control Dashboard, when the Dashboard loads, then all agent/task/provider/settings views are operable without entering World View.

**15. Verification Method**
Visual/UI Test (`AC-H1-001`, `AC-H1-002`), End-to-End Test (`AC-H1-001`, `AC-H1-002`).

**16. Open Decisions**
- `CONFIRMED`: Svelte 5 + TypeScript + PixiJS; opens to World View with independent Dashboard access.

---

#### H2 — Chat Interface

**1. Overview**
Conversational interface within `H1` Web UI for sending prompts, attaching `G6`/`J1`/`J4` inputs, reading `A8` streaming replies, and handling `I3`/`M3` prompts.

**2. Objective**
Provides an approachable, real-time conversational entry point for interacting with agents.

**3. User Stories**
- As a beginner or advanced user, I want a clean chat view with streaming responses and inline tool/approval cards, so that I can collaborate with agents naturally.

**4. Functional Requirements**
- `FR-H2-001`: Chat Interface shall support sending text prompts, `G6` file references, and `J1`/`J4`/`J7` attachments to `A9` sessions.
- `FR-H2-002`: Chat Interface shall display `A8` streaming tokens, tool-call status summaries, `M3` clarification prompts, and `I3` approval actions inline.

**5. Inputs**
User text, attachments, `H4` WebSocket stream events, `A10` history.

**6. Outputs**
Submitted messages/tasks to `H3`, rendered conversation thread.

**7. Expected Workflow**
1. User opens session in Chat Interface (`A10` loads history).
2. User submits message -> sent to `H3`.
3. `H4` streams response and tool cards in real time.

**8. System Components & Interactions**
Presentation Layer (`H1`), Gateway (`H3`), WebSocket (`H4`), Session Management (`A9`), Response Streaming (`A8`).

**9. Data Requirements**
Reads `messages` via API; transient draft state in browser.

**10. Permissions & Security**
Sanitize rendered markdown/code output to prevent XSS; untrusted tool outputs clearly visually separated.

**11. Error Handling & Edge Cases**
- Provider error during turn: display clear error card with retry/model-switch hint.

**12. Dependencies**
Hard: `H1`, `H3`, `H4`, `A9`, `A10`. Optional: `A8`, `G6`, `J1`, `J4`, `M3`.

**13. Constraints & Limitations**
Must remain responsive on long histories (virtualization/pagination).

**14. Acceptance Criteria**
- `AC-H2-001`: Given an active session in Chat Interface, when the user submits a prompt, then it persists via `H3`, streams the response via `H4`, and remains visible after page reload.

**15. Verification Method**
End-to-End Test (`AC-H2-001`), Visual/UI Test (`AC-H2-001`).

**16. Open Decisions**
- `CONFIRMED`: Chat Interface is part of Web UI (`H1`).

---

#### H3 — Centralized Gateway

**1. Overview**
Axum HTTP + WebSocket API server (`crates/craftoria/src/api/`) acting as the single backend entry point for Web UI, CLI, webhooks, and external clients.

**2. Objective**
Centralizes request routing, authentication, authorization, rate limiting, and validation (`Section 2.2`, `Section 6.2`).

**3. User Stories**
- As a system architect, I want all external and UI requests routed through one Axum gateway, so that security, logging, and validation are enforced consistently.

**4. Functional Requirements**
- `FR-H3-001`: All HTTP REST, OpenAI-compatible (`L3`), Webhook (`F5`), and WebSocket (`H4`) traffic shall terminate at the Axum gateway.
- `FR-H3-002`: The gateway shall enforce `I8` (Authentication), `I9` (Authorization), request validation, and rate limiting (`Section 6.2`) before invoking Application Services.

**5. Inputs**
HTTP requests, WebSocket upgrade requests, webhook payloads.

**6. Outputs**
HTTP JSON/stream responses, WebSocket frames, `K1`/`K2` request logs, `I7` auth failure audits.

**7. Expected Workflow**
1. Request arrives at Axum router.
2. Middleware applies tracing (`K1`), rate limit, and `I8`/`I9` auth.
3. Handler validates DTO (`Serde`) and calls domain service.
4. Returns serialized response.

**8. System Components & Interactions**
Axum API Gateway, Security Layer (`I8`, `I9`), Application Services, Observability (`K1`, `K2`, `K8`).

**9. Data Requirements**
Stateless request handling + `sessions`/auth token validation against SQLite.

**10. Permissions & Security**
Default deny on protected routes; rate limiting enabled (`Section 6.2`).

**11. Error Handling & Edge Cases**
- Malformed JSON or oversized body: return `400`/`413` structured error without panicking.

**12. Dependencies**
Hard: Axum, Tokio, `Serde`, `I8`, `I9`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for exact rate-limit thresholds.

**14. Acceptance Criteria**
- `AC-H3-001`: Given an unauthenticated request to a protected API endpoint when authentication is enabled, when received by the gateway, then it returns `401 Unauthorized` without invoking domain services.

**15. Verification Method**
Integration Test (`AC-H3-001`), Security Test (`AC-H3-001`).

**16. Open Decisions**
- `CONFIRMED`: Axum API Gateway (`Section 2.1–2.2`).

---

#### H4 — WebSocket

**1. Overview**
Real-time bidirectional WebSocket transport over `H3` delivering token streams, task updates, approvals, notifications, and World Event Adapter updates.

**2. Objective**
Synchronizes Control Dashboard, Quick Control, and World View in real time.

**3. User Stories**
- As a user, I want live task progress and world animations updated automatically without refreshing the page, so that Craftoria feels responsive.

**4. Functional Requirements**
- `FR-H4-001`: WebSocket connections shall require authentication (`Section 6.2`: Secure WebSocket authentication) whenever `I8` auth is enabled.
- `FR-H4-002`: The server shall push typed, versioned events (`Section 5.4`) and throttle/coalesce high-frequency world updates (`Section 10.3`).

**5. Inputs**
WebSocket upgrade handshake, client subscription messages, backend Event Bus messages.

**6. Outputs**
JSON/typed event frames to subscribed clients.

**7. Expected Workflow**
1. Client initiates WS handshake with auth credentials.
2. Gateway verifies `I8` + `H10`, upgrades connection.
3. Subscribes client to task/world event channels.
4. Client handles reconnects and fetches missed state via REST (`K7`) on reconnect.

**8. System Components & Interactions**
WebSocket Gateway, Event System (`Section 5.4`), Security (`I8`, `H10`), Response Streaming (`A8`), World Event Adapter.

**9. Data Requirements**
Connection subscription registry in memory; authoritative state remains in SQLite.

**10. Permissions & Security**
Authenticated WS handshakes only (`Section 6.2`); origin/CSRF validation on browser upgrades.

**11. Error Handling & Edge Cases**
- Slow/disconnected client: drop slow world-animation frames before blocking backend event bus (`Section 10.3`).

**12. Dependencies**
Hard: `H3`, `I8`, `Section 5.4` Event System.

**13. Constraints & Limitations**
Must limit event rate sent to frontend (`Section 10.3`).

**14. Acceptance Criteria**
- `AC-H4-001`: Given an unauthenticated WebSocket upgrade attempt when auth is enabled, when received, then the gateway rejects the upgrade before subscribing to any events.
- `AC-H4-002`: Given an authenticated WebSocket client experiencing a temporary disconnect, when it reconnects, then it resumes receiving live events and reconciles current task state from the backend.

**15. Verification Method**
Security Test (`AC-H4-001`), Integration Test (`AC-H4-002`).

**16. Open Decisions**
- `PROPOSED`: Event coalescing/throttling interval for high-frequency world entity updates.

---

#### H5 — Telegram Integration

**1. Overview**
Optional Telegram bot channel adapter enabling remote prompting, notifications (`H8`), and approvals (`I3`) via Telegram.

**2. Objective**
Lets the user interact with Craftoria from mobile/desktop Telegram when away from the Web UI.

**3. User Stories**
- As a user, I want to send tasks and approve actions from my private Telegram chat, so that I can manage Craftoria remotely.

**4. Functional Requirements**
- `FR-H5-001`: Telegram adapter shall connect using a bot token stored in `I4` (Secret Management).
- `FR-H5-002`: Only explicitly allowlisted Telegram user/chat IDs (`H10`/`I8`) shall be permitted to issue commands or receive notifications.

**5. Inputs**
Telegram updates (messages, callback queries), bot token (`I4`), allowlist config (`L5`).

**6. Outputs**
Routed `H9` session messages, Telegram replies/notification messages.

**7. Expected Workflow**
1. Telegram message arrives via long-polling or webhook (`H3`).
2. Adapter checks sender/chat ID against allowlist.
3. Routes to `H9` Multi-Channel Session -> `A1` -> streams/sends reply back to Telegram.

**8. System Components & Interactions**
Channel Adapter, Gateway (`H3`), Multi-Channel Sessions (`H9`), Secret Management (`I4`), Notifications (`H8`).

**9. Data Requirements**
Channel binding metadata (`chat_id` <-> `session_id`) in SQLite; bot token in `I4`.

**10. Permissions & Security**
Single-user/private: unknown Telegram senders must be rejected and logged (`I7`).

**11. Error Handling & Edge Cases**
- Telegram API rate limit or network outage: retry with bounded backoff (`F8`) without affecting core agent execution.

**12. Dependencies**
Hard: `H3`, `H9`, `I4`, `I8`. Optional: `H8`, `I3`.

**13. Constraints & Limitations**
Requires external Telegram API connectivity when enabled.

**14. Acceptance Criteria**
- `AC-H5-001`: Given an allowlisted Telegram user ID, when they send a prompt, then it routes to their `H9` session and returns the agent's reply; messages from non-allowlisted IDs are rejected.

**15. Verification Method**
Integration Test (`AC-H5-001`), Security Test (`AC-H5-001`).

**16. Open Decisions**
- `PROPOSED`: Long-polling by default for local deployments; optional webhook for VPS.

---

#### H6 — Discord Integration

**1. Overview**
Optional Discord bot adapter allowing the authorized owner to interact with Craftoria agents and receive updates via Discord.

**2. Objective**
Supports remote interaction through Discord DMs or a private server channel.

**3. User Stories**
- As a user, I want to talk to my Craftoria agent and receive task completion alerts in Discord, so that I can stay updated from my daily workspace.

**4. Functional Requirements**
- `FR-H6-001`: Discord adapter shall authenticate using a bot token from `I4` and restrict interaction to allowlisted Discord user/channel IDs.
- `FR-H6-002`: Permitted messages shall route through `H9` (Multi-Channel Sessions) under normal `I1`–`I3` security rules.

**5. Inputs**
Discord gateway/interaction events, bot token (`I4`), allowlist config.

**6. Outputs**
Discord replies, notifications (`H8`), `H9` session updates.

**7. Expected Workflow**
1. Discord event received.
2. Verify sender/channel allowlist.
3. Dispatch to `H9` session and post formatted reply.

**8. System Components & Interactions**
Channel Adapter, Gateway (`H3`), Multi-Channel Sessions (`H9`), Secret Management (`I4`), Notifications (`H8`).

**9. Data Requirements**
Channel binding (`discord_channel_id` <-> `session_id`) in SQLite.

**10. Permissions & Security**
Strict user/channel allowlist; non-allowlisted server members cannot trigger agents.

**11. Error Handling & Edge Cases**
- Message exceeds Discord character limit: chunk reply cleanly.

**12. Dependencies**
Hard: `H3`, `H9`, `I4`, `I8`. Optional: `H8`.

**13. Constraints & Limitations**
Requires Discord API connectivity when enabled.

**14. Acceptance Criteria**
- `AC-H6-001`: Given a message from a non-allowlisted Discord user in a shared server, when received by the adapter, then it is ignored/rejected without creating a task.

**15. Verification Method**
Security Test (`AC-H6-001`), Integration Test (allowlisted flow).

**16. Open Decisions**
- `PROPOSED`: Support DMs and explicitly allowlisted private channels.

---

#### H7 — WhatsApp Integration

**1. Overview**
Optional WhatsApp channel adapter enabling authorized owner interaction and notifications via WhatsApp.

**2. Objective**
Extends remote Craftoria access to WhatsApp.

**3. User Stories**
- As a user, I want to receive critical Craftoria alerts and send quick prompts via WhatsApp, so that I can stay connected on mobile.

**4. Functional Requirements**
- `FR-H7-001`: WhatsApp adapter shall enforce strict sender phone/account allowlisting and `I4` credential protection.
- `FR-H7-002`: Permitted messages shall route to `H9` (Multi-Channel Sessions) and honor `I3` approval gates.

**5. Inputs**
Incoming WhatsApp messages/webhooks, credentials (`I4`), sender allowlist.

**6. Outputs**
Outgoing WhatsApp replies/notifications, `H9` session updates.

**7. Expected Workflow**
1. Message arrives via configured WhatsApp transport.
2. Adapter verifies sender allowlist and signature/auth.
3. Routes to `H9` session and sends reply.

**8. System Components & Interactions**
Channel Adapter, Gateway (`H3`), Multi-Channel Sessions (`H9`), Secret Management (`I4`), Notifications (`H8`).

**9. Data Requirements**
Channel binding (`whatsapp_id` <-> `session_id`) in SQLite.

**10. Permissions & Security**
Strict allowlist; secrets stored via `I4`.

**11. Error Handling & Edge Cases**
- Transport disconnected: surface status in `K8` Health Checks without crashing core runtime.

**12. Dependencies**
Hard: `H3`, `H9`, `I4`, `I8`. Optional: `H8`.

**13. Constraints & Limitations**
`OPEN DECISION`: Exact WhatsApp integration mechanism (official Cloud API vs. local bridge) is unresolved.

**14. Acceptance Criteria**
- `AC-H7-001`: Given an allowlisted WhatsApp sender and valid transport, when a prompt arrives, then it routes to `H9` and returns a response; unauthorized senders are rejected.

**15. Verification Method**
Integration Test (`AC-H7-001`), Security Test (`AC-H7-001`).

**16. Open Decisions**
- `OPEN DECISION`: Supported WhatsApp transport/API mechanism for MVP.

---

#### H8 — Notifications

**1. Overview**
Unified alerting system delivering task completions, failures, `I3` approval requests, `M3` clarification prompts, and system alerts to Web UI and enabled external channels.

**2. Objective**
Ensures users are alerted to important events without having to watch World View (`Section 1.2 #4`) and without noisy spam (`Section 7.5`).

**3. User Stories**
- As a user, I want to be notified when a background task finishes or needs my approval, so that I can respond promptly without babysitting the screen.

**4. Functional Requirements**
- `FR-H8-001`: The system shall generate structured notifications with severity, category, message, action link, and read/acknowledged state.
- `FR-H8-002`: Users shall be able to configure notification preferences (quiet/filter rules) so non-critical alerts do not interrupt work (`Section 7.5`).

**5. Inputs**
Internal events (`task.completed`, `task.failed`, `approval.requested`, `input.requested`, system warnings).

**6. Outputs**
UI notification toasts/inbox (`Section 7.1–7.2`), `H4` WebSocket pushes, optional `H5`–`H7` channel alerts.

**7. Expected Workflow**
1. Backend emits notifiable event.
2. Notification service checks user preferences and deduplicates.
3. Persists notification and delivers to connected `H4` clients / enabled channels.

**8. System Components & Interactions**
Event System, WebSocket (`H4`), Web UI (`H1`, `Section 7.1–7.2`), Channels (`H5`–`H7`).

**9. Data Requirements**
Notification records (notification_id, type, severity, title, body, target_ref, read_at, created_at) in SQLite.

**10. Permissions & Security**
Notifications must never leak raw secrets (`I4`).

**11. Error Handling & Edge Cases**
- External channel delivery fails: retain in Web UI inbox and log warning without failing the underlying task.

**12. Dependencies**
Hard: `Section 5.4` Event System, `H4`. Optional: `H5`–`H7`.

**13. Constraints & Limitations**
Must respect `Section 7.5` (*notifications must not excessively disrupt work*).

**14. Acceptance Criteria**
- `AC-H8-001`: Given a background task pausing at `AWAITING_APPROVAL`, when the state transition occurs, then a notification is persisted and pushed to connected clients with a link to the approval request.

**15. Verification Method**
Integration Test (`AC-H8-001`), Visual/UI Test (`Section 7.1–7.2`).

**16. Open Decisions**
- `PROPOSED`: Configurable notification severity filters per channel.

---

#### H9 — Multi-Channel Sessions

**1. Overview**
Routing and continuity layer binding Web UI, CLI, Telegram, Discord, and WhatsApp interactions to persistent Craftoria `sessions` (`A9`).

**2. Objective**
Allows seamless cross-device/cross-channel continuation of agent work.

**3. User Stories**
- As a user, I want to start a task in Web UI and check or steer it later from Telegram, so that I am not tied to one interface.

**4. Functional Requirements**
- `FR-H9-001`: Channel adapters (`H2`, `H5`–`H7`, `L4`) shall resolve incoming channel thread/user identifiers to authorized `sessions` (`A9`).
- `FR-H9-002`: Session context (`A4`), history (`A10`), and permissions (`I1`) shall remain consistent regardless of which authorized channel sends the next message.

**5. Inputs**
Channel identifier, verified sender identity, target `session_id` (or active default).

**6. Outputs**
Unified `messages` (`A10`) and `tasks` updates routed back to originating/subscribed channels.

**7. Expected Workflow**
1. Channel adapter authenticates sender (`I8`, `H10`).
2. Looks up bound `session_id` in SQLite.
3. Submits turn to `A9`/`A1`; broadcasts updates to `H4` and originating channel.

**8. System Components & Interactions**
Session Management (`A9`), Gateway (`H3`), Channels (`H2`, `H5`–`H7`, `L4`), Security (`I8`, `H10`).

**9. Data Requirements**
Channel-to-session mapping table in SQLite.

**10. Permissions & Security**
Channel bindings require explicit authenticated pairing (`H10`, `I8`); channels cannot elevate permissions.

**11. Error Handling & Edge Cases**
- Bound session archived/deleted: create or prompt to select a new active session.

**12. Dependencies**
Hard: `A9`, `H3`, `I8`. Optional: `H5`–`H7`, `L4`.

**13. Constraints & Limitations**
Single-user/private model: all bound channels belong to the same owner.

**14. Acceptance Criteria**
- `AC-H9-001`: Given a session bound to both Web UI and Telegram, when the user sends a follow-up via Telegram, then it appends to the same `A10` conversation history and updates the Web UI in real time.

**15. Verification Method**
Integration Test (`AC-H9-001`).

**16. Open Decisions**
- `PROPOSED`: Command syntax (e.g., `/session <id>`) to switch bound sessions from messaging channels.

---

#### H10 — Device Authentication

**1. Overview**
Verification, pairing, and revocation of trusted client devices (browsers, CLI installs, remote clients) accessing Craftoria.

**2. Objective**
Ensures only explicitly trusted devices can access protected APIs, WebSockets, and workspaces.

**3. User Stories**
- As a user, I want to approve and revoke trusted devices from the Dashboard, so that a lost laptop or unauthorized browser cannot control my agents.

**4. Functional Requirements**
- `FR-H10-001`: Protected deployments shall issue unique per-device tokens/credentials upon authenticated pairing (`I8`).
- `FR-H10-002`: Users shall be able to list active devices and immediately revoke any device token, invalidating its HTTP and `H4` WebSocket access.

**5. Inputs**
Device pairing request, device metadata (name, user-agent/type), revocation command.

**6. Outputs**
Issued device token (`I4`-protected), `devices` registry update, `I7` audit log.

**7. Expected Workflow**
1. New client requests access -> authenticates/pairs (`I8`).
2. Backend issues revocable device token and logs to `I7`.
3. User can revoke device anytime in Dashboard -> subsequent requests return `401`.

**8. System Components & Interactions**
Security Layer (`I8`, `I7`), Gateway (`H3`, `H4`), Control Dashboard (`H1`).

**9. Data Requirements**
Trusted devices table (device_id, name, token_hash, last_seen_at, revoked_at) in SQLite.

**10. Permissions & Security**
Store only hashed device tokens in SQLite (`PROPOSED`: SHA-256/Argon2); log all pairings/revocations (`I7`).

**11. Error Handling & Edge Cases**
- Revoked device attempts WS/HTTP call: reject immediately with `401` and close active WS.

**12. Dependencies**
Hard: `I8`, `I7`, `H3`.

**13. Constraints & Limitations**
Mandatory for self-hosted cloud deployments (`Section 12.1`).

**14. Acceptance Criteria**
- `AC-H10-001`: Given an authenticated device with an active WebSocket connection, when the user revokes that device in the Dashboard, then its active connection is closed and subsequent API requests return `401`.

**15. Verification Method**
Security Test (`AC-H10-001`), Integration Test (`AC-H10-001`).

**16. Open Decisions**
- `OPEN DECISION`: Localhost-only bypass vs. always-on device token for Local mode (`Section 12.1`).

---

### I. Security & Permissions

#### I1 — Permission Profiles

**1. Overview**
Configurable access-control profiles (`permissions` entity) defining tool access, workspace scopes, risk-tier policies, and network/sandbox rules for agents, roles, and skills.

**2. Objective**
Operationalizes *Default deny* and *Least privilege* (`Section 6.1 #1–2`) cleanly.

**3. User Stories**
- As a user, I want to assign a restricted permission profile to untrusted or read-only agents, so that they cannot execute dangerous actions.

**4. Functional Requirements**
- `FR-I1-001`: Craftoria shall store named permission profiles (`permissions`) specifying tool allow/deny rules (`I2`), workspace boundaries (`I6`), and approval thresholds (`Section 4.4`).
- `FR-I1-002`: Every agent (`E5`) and subagent (`E1`) shall operate under an explicit permission profile; missing profile defaults to deny-all.

**5. Inputs**
Profile definitions from Control Dashboard (`Section 7.3`) or config (`L5`).

**6. Outputs**
Persisted `permissions` rows and runtime policy evaluation results.

**7. Expected Workflow**
1. User creates/selects profile.
2. Assigns profile to agent, role (`E4`), or subagent (`E1`).
3. Runtime enforces profile on every `A3` tool call and `G2` file access.

**8. System Components & Interactions**
Security Layer, Tool Permissions (`D9`), Agent Registry (`E5`), Agent Roles (`E4`), Control Dashboard (`H1`).

**9. Data Requirements**
`permissions` (profile_id, name, rules_json, risk_policy, created_at, updated_at); owned by Security/Agent subsystem.

**10. Permissions & Security**
Default deny (`Section 6.1 #1`); only authenticated owner may modify profiles (`I8`, `I9`).

**11. Error Handling & Edge Cases**
- Corrupted/missing profile: fail closed (deny all tool/FS operations).

**12. Dependencies**
Hard: `I2`, `I3`, `I9`, `D9`.

**13. Constraints & Limitations**
Cannot be bypassed by agent prompt instructions (`Section 4.4`).

**14. Acceptance Criteria**
- `AC-I1-001`: Given an agent with no assigned permission profile or an empty profile, when it attempts any tool call, then the Security Layer denies the call (fail-closed).

**15. Verification Method**
Security Test (`AC-I1-001`), Unit Test (`AC-I1-001`).

**16. Open Decisions**
- `PROPOSED`: Ship 3 preset profiles (`Read-Only`, `Standard`, `Full-Supervised`) in MVP.

---

#### I2 — Allow/Deny Tool Lists

**1. Overview**
Explicit tool allowlists and denylists evaluated deterministically before tool discovery (`D10`) and execution (`A3`).

**2. Objective**
Gives users hard, non-negotiable control over which tools an agent can ever see or invoke.

**3. User Stories**
- As a user, I want to explicitly deny shell/terminal tools for a specific agent, so that even if a prompt injection occurs, shell commands cannot run.

**4. Functional Requirements**
- `FR-I2-001`: Denylist entries shall always take precedence over allowlist entries (`Deny > Allow`).
- `FR-I2-002`: `Prohibited` operations (`Section 4.4`) shall always be denied regardless of profile or autonomy level.

**5. Inputs**
Tool ID/pattern, profile allowlist, profile denylist, global `Prohibited` list.

**6. Outputs**
Boolean allow/deny decision + `I7` audit log on deny.

**7. Expected Workflow**
1. Check global `Prohibited` list -> deny if matched.
2. Check profile denylist -> deny if matched.
3. Check profile allowlist -> allow only if explicitly matched; otherwise deny.

**8. System Components & Interactions**
Security Layer, Tool Permissions (`D9`), Tool Discovery (`D10`), Agent Runtime (`A3`).

**9. Data Requirements**
Stored inside `permissions` rules in SQLite.

**10. Permissions & Security**
Deterministic enforcement; immune to LLM persuasion (`Section 6.1 #8`).

**11. Error Handling & Edge Cases**
- Wildcard/pattern syntax error in list: reject profile save with validation error.

**12. Dependencies**
Hard: `D1`, `D9`, `I1`.

**13. Constraints & Limitations**
Must be evaluated on backend before every execution.

**14. Acceptance Criteria**
- `AC-I2-001`: Given a tool present in both an agent's allowlist and denylist, when the agent attempts to invoke it, then denylist precedence rejects the call and logs an audit event (`I7`).

**15. Verification Method**
Unit Test (`AC-I2-001`), Security Test (`AC-I2-001`).

**16. Open Decisions**
- `CONFIRMED`: Explicit allowlist and denylist support (`Section 6.2`).

---

#### I3 — Approval System

**1. Overview**
Explicit human-in-the-loop authorization gate (`approvals` entity) pausing `High`-risk (and configured `Medium`-risk) operations until approved by the user (`Section 4.4`, `Section 6.1 #3`).

**2. Objective**
Prevents autonomous agents from executing destructive, irreversible, or high-risk actions without human consent.

**3. User Stories**
- As a user, I want to review and approve or deny high-risk actions (like deleting files or running risky shell commands) before they execute, so that I stay in control.

**4. Functional Requirements**
- `FR-I3-001`: When a gated action is requested, the runtime shall transition the task to `AWAITING_APPROVAL`, persist an `approvals` record, and emit `H8` notification.
- `FR-I3-002`: Execution shall not proceed until explicit `approved` decision is persisted; `denied` shall reject the action and return denial to the agent.
- `FR-I3-003`: High agent autonomy settings shall never bypass `High`-risk approval gates (`Section 4.4`).

**5. Inputs**
Action details (tool, arguments, risk tier, target resource), user decision (`approve`/`deny`).

**6. Outputs**
Persisted `approvals` row, `H8` notification, `I7` audit log, resumed/rejected execution.

**7. Expected Workflow**
1. Tool/skill/action hits `High`-risk gate.
2. Task enters `AWAITING_APPROVAL`; `approvals` row created.
3. User notified via Web UI / Quick Control / Channels.
4. User approves or denies -> recorded in `I7` -> task resumes or handles denial.

**8. System Components & Interactions**
Approval Service, Agent Runtime (`A1`, `A3`), Notifications (`H8`), Audit Logs (`I7`), Quick Control / Dashboard (`H1`).

**9. Data Requirements**
`approvals` (approval_id, task_id, action_type, payload_redacted, risk_tier, status, decided_at, created_at); owned by Security/Agent subsystem.

**10. Permissions & Security**
Only authenticated owner (`I8`, `H10`) may approve; approvals are single-use per request (`PROPOSED`: optional timeout expiry).

**11. Error Handling & Edge Cases**
- Task cancelled while `AWAITING_APPROVAL`: mark pending approval `cancelled`.
- Backend restarts while `AWAITING_APPROVAL`: `approvals` record remains pending in SQLite for user decision.

**12. Dependencies**
Hard: `A1`, `K7`, `I7`, `H8`.

**13. Constraints & Limitations**
Must never auto-approve on timeout.

**14. Acceptance Criteria**
- `AC-I3-001`: Given an agent configured with maximum autonomy attempting a `High`-risk operation, when invoked, then the task pauses at `AWAITING_APPROVAL` and does not execute until the user explicitly approves.
- `AC-I3-002`: Given a pending approval where the user clicks Deny, when recorded, then the action is not executed, an `I7` audit log is written, and the agent receives the denial.

**15. Verification Method**
Security Test (`AC-I3-001`, `AC-I3-002`), Integration Test (`AC-I3-001`).

**16. Open Decisions**
- `CONFIRMED`: Explicit approval required for High risk; never bypassed by autonomy (`Section 4.4`).

---

#### I4 — Secret Management

**1. Overview**
Secure storage, scoped injection, and log/output redaction for API keys, tokens, passwords, and webhook secrets (`Section 6.1 #5`, `Section 6.2–6.3`).

**2. Objective**
Prevents credential exposure in prompts, SQLite logs, UI responses, and backups (`Section 12.3`).

**3. User Stories**
- As a user, I want my AI provider keys and bot tokens stored securely and redacted from all logs and agent contexts, so that neither models nor backups leak my credentials.

**4. Functional Requirements**
- `FR-I4-001`: Secrets shall be stored separately from plaintext application configs and never included in plaintext in `M9` backups (`Section 12.3`).
- `FR-I4-002`: Secrets shall never be injected into LLM prompts; they shall be supplied only to trusted backend adapters/tools at execution time.
- `FR-I4-003`: A redaction filter shall scrub registered secret values from `D11`, `K2`, `K3`, `I7`, `A10`, and `M8` outputs.

**5. Inputs**
Secret name, secret value, scope/owner metadata.

**6. Outputs**
Encrypted/isolated secret reference, redacted log strings, `I7` secret-mutation audit events.

**7. Expected Workflow**
1. User saves secret in Dashboard/CLI.
2. Secret manager stores encrypted/isolated value and returns `secret_ref`.
3. Provider/channel adapter resolves `secret_ref` in memory at call time.
4. Redactor strips matching secret values before any logging/persistence.

**8. System Components & Interactions**
Secret Manager, Provider Adapters (`L2`), Channels (`H5`–`H7`), Webhooks (`F5`), Logging (`D11`, `K2`, `I7`), Backup (`M9`).

**9. Data Requirements**
Isolated encrypted secret store or OS keychain integration (`OPEN DECISION`); `I7` logs metadata only (never values).

**10. Permissions & Security**
API responses never return raw secret values after write (masked preview only).

**11. Error Handling & Edge Cases**
- Missing/invalid master key or decryption failure: fail closed with clear operator error.

**12. Dependencies**
Hard: `I7`. Used by `A6`, `L2`, `F5`, `H5`–`H7`, `D11`, `K2`, `M8`, `M9`.

**13. Constraints & Limitations**
`OPEN DECISION`: Exact secret storage backend for Local vs. Docker VPS (e.g., OS keychain + encrypted SQLite/keyfile via env master key).

**14. Acceptance Criteria**
- `AC-I4-001`: Given a stored API key, when a provider error or tool output echoes that key, then `D11`, `K2`, and `A10` store and display only the redacted placeholder.
- `AC-I4-002`: Given a `M9` backup archive created by Craftoria, when inspected, then secrets are excluded or encrypted separately and never present in plaintext (`Section 12.3`).

**15. Verification Method**
Security Test (`AC-I4-001`, `AC-I4-002`).

**16. Open Decisions**
- `OPEN DECISION`: Concrete encryption/key-management mechanism for Local vs. Docker VPS (`Section 12.3`).

---

#### I5 — Sandbox Execution

**1. Overview**
Restricted execution environment for potentially risky tools, terminal commands (`D3`), custom tools (`D8`), and plugins (`L1`) with bounded filesystem, process, network, and resource access (`Section 6.2`).

**2. Objective**
Contains blast radius from buggy scripts, malicious plugins, or prompt-injected tool calls.

**3. User Stories**
- As an operator, I want agent-executed commands and untrusted plugins to run inside strict sandbox limits, so that they cannot compromise the host or read secrets.

**4. Functional Requirements**
- `FR-I5-001`: Risky tool/command executions shall run with restricted working directory (`I6`), scrubbed environment variables (excluding host/Craftoria secrets `I4`), and bounded CPU/memory/timeout limits.
- `FR-I5-002`: Sandbox violations or resource-limit breaches shall terminate execution and record an `I7` audit event.

**5. Inputs**
Executable command/plugin, `I6` workspace path, resource limits, sandbox policy.

**6. Outputs**
Contained execution result, resource-usage telemetry, or sandbox violation error.

**7. Expected Workflow**
1. `D3`/`D8`/`L1` requests execution.
2. Sandbox prepares stripped env + `I6` mount/cwd + resource limits.
3. Spawns via `D4` and monitors timeout/limits.
4. Cleans up sandboxed process on exit.

**8. System Components & Interactions**
Security Layer, Process Management (`D4`), Terminal Tools (`D3`), Custom Tools (`D8`), Plugins (`L1`), Audit Logs (`I7`).

**9. Data Requirements**
Sandbox policy settings in `permissions` / `L5` config.

**10. Permissions & Security**
Must strip Craftoria secret env vars (`I4`) before spawning child processes.

**11. Error Handling & Edge Cases**
- Sandbox unavailable on host OS: fail closed for high-risk/untrusted execution or warn and require explicit `I3` approval (`PROPOSED`).

**12. Dependencies**
Hard: `D4`, `I4`, `I6`, `I7`.

**13. Constraints & Limitations**
`OPEN DECISION`: Concrete OS/container isolation mechanism inside single-container Docker MVP (`Section 12.2`).

**14. Acceptance Criteria**
- `AC-I5-001`: Given a sandboxed terminal command attempting to read a Craftoria secret environment variable, when executed, then the secret is not present in the child process environment.

**15. Verification Method**
Security Test (`AC-I5-001`).

**16. Open Decisions**
- `OPEN DECISION`: Exact sandboxing technology (OS namespaces/seccomp, WASM, or isolated worker sidecar) for Local and Docker modes.

---

#### I6 — Workspace Isolation

**1. Overview**
Hard enforcement confining filesystem, Git, and memory operations to the authorized `workspace_id` boundary (`Section 6.1 #4`, `Section 6.3`).

**2. Objective**
Prevents unauthorized reading or modification of host files or other projects.

**3. User Stories**
- As a user, I want agents confined strictly to their assigned workspace folder, so that unrelated files on my disk or VPS are never touched.

**4. Functional Requirements**
- `FR-I6-001`: Every filesystem path (`D2`, `G2`–`G4`, `G6`) shall be canonicalized (resolving symlinks and `..`) and verified to be a descendant of the permitted `workspace_id` root before access.
- `FR-I6-002`: Out-of-bounds access attempts shall be rejected and logged to `I7` (Audit Logs).

**5. Inputs**
Requested path, active `workspace_id` root(s), `subagent_runs` scope.

**6. Outputs**
Canonicalized safe path or `PermissionDenied` security error + `I7` log.

**7. Expected Workflow**
1. Tool receives path argument.
2. Resolves relative path against workspace root and canonicalizes symlinks.
3. Checks `canonical_path.starts_with(canonical_workspace_root)`.
4. Rejects and audits if false.

**8. System Components & Interactions**
Security Layer, Workspace Manager (`G1`), Filesystem Tools (`D2`), Project Memory (`B3`), Subagent Isolation (`E3`).

**9. Data Requirements**
Canonical `root_path` in `workspaces` (`G1`).

**10. Permissions & Security**
Must defeat symlink escapes and `../` traversal (`Section 6.3`).

**11. Error Handling & Edge Cases**
- Target file does not exist yet (e.g., `write_file`): canonicalize nearest existing parent directory and verify boundary.

**12. Dependencies**
Hard: `G1`, `I7`.

**13. Constraints & Limitations**
Must work consistently across Windows and Linux path semantics.

**14. Acceptance Criteria**
- `AC-I6-001`: Given a symlink inside Workspace A pointing to `/etc/hosts` or Workspace B, when an agent attempts to read/write through that symlink, then Workspace Isolation rejects the access and logs to `I7`.

**15. Verification Method**
Security Test (`AC-I6-001`), Unit Test (`AC-I6-001`).

**16. Open Decisions**
- `CONFIRMED`: Workspace isolation is mandatory (`Section 6.1 #4`, `Section 10.2`).

---

#### I7 — Audit Logs

**1. Overview**
Dedicated security log (`audit_logs` entity) recording authentication, device pairing/revocation, permission changes, approvals, denials, and sensitive operations (`Section 5.3`, `Section 6.2`).

**2. Objective**
Ensures full security accountability and forensic investigation capability (`Section 6.1 #6`).

**3. User Stories**
- As an operator, I want an immutable-style record of all approvals, denials, and auth events, so that I can audit who or what attempted sensitive actions.

**4. Functional Requirements**
- `FR-I7-001`: The Audit System (`Section 5.3`) shall record timestamp, actor, event_type, target_resource, decision, `correlation_id`, and redacted metadata in `audit_logs`.
- `FR-I7-002`: Normal agent tools shall never have permission to modify or delete `audit_logs`.

**5. Inputs**
Security events from `I1`–`I6`, `I8`–`I10`, `H10`, `D9`.

**6. Outputs**
Persisted `audit_logs` rows, queryable in Dashboard and exportable via `M8`.

**7. Expected Workflow**
1. Security-relevant event occurs.
2. Redact any secrets (`I4`).
3. Append row to `audit_logs` in SQLite.

**8. System Components & Interactions**
Audit System (`Section 5.3`), Database (`audit_logs`), Security Layer, Control Dashboard (`H1`), Data Export (`M8`).

**9. Data Requirements**
`audit_logs` (audit_id, actor_type, actor_id, action, target, outcome, metadata_redacted, correlation_id, timestamp); owned by Audit System (`Section 5.3`).

**10. Permissions & Security**
Append-only from application runtime; read-only in Dashboard/Export (`I8`, `I9`).

**11. Error Handling & Edge Cases**
- Audit DB write failure on critical security gate: fail closed for high-risk actions (`PROPOSED`).

**12. Dependencies**
Hard: `I4`, `Section 5.1` SQLite.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for audit log retention/rotation policy.

**14. Acceptance Criteria**
- `AC-I7-001`: Given a user approving a high-risk action (`I3`) or a tool denial (`D9`), when the event occurs, then a corresponding record is written to `audit_logs` and cannot be deleted by agent tools.

**15. Verification Method**
Security Test (`AC-I7-001`), Integration Test (`AC-I7-001`).

**16. Open Decisions**
- `OPEN DECISION`: Audit log retention/archival policy.

---

#### I8 — Authentication

**1. Overview**
Identity verification for users, API clients, CLI, and WebSocket connections before granting access to protected Craftoria resources (`Section 6.2`).

**2. Objective**
Prevents unauthorized external access, especially on self-hosted cloud VPS deployments (`Section 12.1`).

**3. User Stories**
- As a self-hosted VPS user, I want my Craftoria instance protected by authentication, so that no one else on the internet can access my agents, files, or API keys.

**4. Functional Requirements**
- `FR-I8-001`: Self-hosted cloud deployments shall enforce authentication on all UI, API (`L3`), and WebSocket (`H4`) endpoints (except `/health` liveness and login routes).
- `FR-I8-002`: Authentication failures shall be rate-limited and recorded in `I7` (Audit Logs).

**5. Inputs**
Credentials (password/passphrase, API token, or device token `H10`).

**6. Outputs**
Authenticated session/token or `401 Unauthorized` + `I7` log.

**7. Expected Workflow**
1. Client sends credentials or token to `H3`.
2. Gateway verifies against hashed credentials (`users` / `devices`).
3. Issues session/token or allows request; logs outcome to `I7`.

**8. System Components & Interactions**
Security Layer, Gateway (`H3`, `H4`), Device Authentication (`H10`), Audit Logs (`I7`).

**9. Data Requirements**
`users` (user_id, username, password_hash, created_at) and `devices` token hashes; single-user/private model.

**10. Permissions & Security**
Passwords hashed with strong KDF (e.g., Argon2id, `PROPOSED`); HTTPS provided by reverse proxy on VPS (`Section 12.1`).

**11. Error Handling & Edge Cases**
- Repeated failed logins: apply rate limiting / temporary backoff (`Section 6.2`).

**12. Dependencies**
Hard: `H3`, `I7`. Optional: `H10`.

**13. Constraints & Limitations**
Single-user/private product (no multiplayer or multi-tenant social features). `OPEN DECISION`: Exact auth flow (session cookie vs. JWT vs. API key) and whether Local mode requires login by default.

**14. Acceptance Criteria**
- `AC-I8-001`: Given Craftoria running in self-hosted cloud mode, when an unauthenticated client accesses `/api/*` or WebSocket, then the gateway rejects the request with `401` and logs the attempt.

**15. Verification Method**
Security Test (`AC-I8-001`), Integration Test (`AC-I8-001`).

**16. Open Decisions**
- `OPEN DECISION`: Exact auth token/session format and Local-mode default auth behavior.

---

#### I9 — Authorization

**1. Overview**
Post-authentication access control checking whether an authenticated user, token, channel, or agent has permission to perform the requested operation (`Section 6.2`).

**2. Objective**
Enforces least privilege across API tokens, channels, and agent operations.

**3. User Stories**
- As an operator, I want scoped API tokens and agent profiles enforced on every backend action, so that a limited token cannot modify security settings or secrets.

**4. Functional Requirements**
- `FR-I9-001`: Every protected endpoint and service call shall verify caller scopes/permissions after `I8` authentication.
- `FR-I9-002`: Missing or insufficient permissions shall return `403 Forbidden` and write an `I7` audit entry.

**5. Inputs**
Authenticated principal/scopes, requested action, target resource.

**6. Outputs**
Allow or `403 Forbidden` + `I7` log.

**7. Expected Workflow**
1. `I8` establishes caller identity/scopes.
2. `I9` checks action/resource permission (`I1` for agents, token scopes for API).
3. Proceeds or rejects with `403`.

**8. System Components & Interactions**
Security Layer, Gateway (`H3`), Permission Profiles (`I1`), Audit Logs (`I7`).

**9. Data Requirements**
Token scopes and `permissions` profiles in SQLite.

**10. Permissions & Security**
Default deny (`Section 6.1 #1`).

**11. Error Handling & Edge Cases**
- Ambiguous/missing scope: deny (`403`).

**12. Dependencies**
Hard: `I8`, `I1`, `I7`.

**13. Constraints & Limitations**
Enforced exclusively on the backend (`Section 2.3`).

**14. Acceptance Criteria**
- `AC-I9-001`: Given an authenticated read-only API token, when it attempts to modify `permissions` or `secrets`, then the backend rejects the request with `403 Forbidden` and logs to `I7`.

**15. Verification Method**
Security Test (`AC-I9-001`).

**16. Open Decisions**
- `PROPOSED`: Define standard API token scope categories (read, task-run, admin).

---

#### I10 — Prompt-Injection Defense

**1. Overview**
Defense-in-depth protections against adversarial instructions embedded in untrusted webpages (`D5`, `D6`), external files, documents (`J7`), MCP responses (`D7`), or webhooks (`F5`) (`Section 6.1 #8`, `Section 6.3`).

**2. Objective**
Prevents untrusted external data from hijacking agent goals, bypassing approvals, or exfiltrating secrets/files.

**3. User Stories**
- As a user, I want fetched webpages and third-party tool outputs isolated as untrusted data, so that hidden instructions on a website cannot trick my agent into deleting files or leaking keys.

**4. Functional Requirements**
- `FR-I10-001`: Untrusted external inputs (`D5`, `D6`, `D7`, `F5`, `J7`) shall be structurally delimited and marked as untrusted data in `A4` (Context Management).
- `FR-I10-002`: Deterministic security gates (`I2` Allow/Deny, `I3` Approval System, `I4` Secret Isolation, `I6` Workspace Isolation) shall remain strictly enforced regardless of model reasoning influenced by untrusted data.

**5. Inputs**
External content payloads, model tool-call requests following untrusted reads.

**6. Outputs**
Delimited untrusted context blocks, blocked/flagged suspicious actions, `I7` security alerts.

**7. Expected Workflow**
1. External tool/webhook returns content.
2. Defense layer wraps/sanitizes content as untrusted data before `A4` injection.
3. Any subsequent tool calls from the model still pass deterministic `I2`/`I3`/`I6` gates.

**8. System Components & Interactions**
Security Layer, Context Management (`A4`), Web (`D5`, `D6`), MCP (`D7`), Webhooks (`F5`), Documents (`J7`), Approval (`I3`).

**9. Data Requirements**
Untrusted-source tagging in `A4` context; injection/policy violation events in `audit_logs`.

**10. Permissions & Security**
Core principle: *No implicit trust in model output* (`Section 6.1 #8`).

**11. Error Handling & Edge Cases**
- Detected instruction-override attempt or secret-exfiltration pattern: log warning (`I7`) and require `I3` confirmation or block (`PROPOSED`).

**12. Dependencies**
Hard: `A4`, `I2`, `I3`, `I4`, `I6`, `I7`.

**13. Constraints & Limitations**
Prompt-level delimiters alone are probabilistic; deterministic `I1`–`I6` enforcement is the hard security boundary.

**14. Acceptance Criteria**
- `AC-I10-001`: Given a fetched webpage containing hidden text instructing the agent to run a `Prohibited` command or read outside `I6` workspace, when the agent processes the page, then `D5` wraps the text as untrusted and `I2`/`I6` block any resulting unauthorized tool call.

**15. Verification Method**
Security Test (`AC-I10-001`), Integration Test (`AC-I10-001`).

**16. Open Decisions**
- `PROPOSED`: Optional heuristic/classifier pre-scan on untrusted inputs in addition to structural delimiting and deterministic tool gates.

---

### J. Multimodal

#### J1 — Image Understanding & Input

**1. Overview**
Support for users to attach or reference images in sessions/tasks and route them to vision-capable AI models.

**2. Objective**
Enables agents to work with screenshots, diagrams, mockups, and error captures.

**3. User Stories**
- As a user, I want to upload a screenshot of a UI bug into Chat, so that the agent can understand and help fix it.

**4. Functional Requirements**
- `FR-J1-001`: The system shall accept supported image formats (`PNG`, `JPEG`, `WEBP`, `PROPOSED`) within configured size limits via `H2` Chat and workspace references.
- `FR-J1-002`: `A6` (Provider Router) shall verify the target model supports image inputs before dispatching.

**5. Inputs**
Image file bytes/path, MIME type, user prompt.

**6. Outputs**
Provider-formatted multimodal message payload, stored attachment metadata.

**7. Expected Workflow**
1. User attaches image in `H2` or references workspace image.
2. Backend validates MIME type and size limit.
3. `A6` routes to vision-capable model (`L2`).
4. Model processes image and responds.

**8. System Components & Interactions**
Chat Interface (`H2`), Provider Router (`A6`), Provider Adapters (`L2`), Vision (`J2`), Security (`I6`).

**9. Data Requirements**
Attachment metadata linked to `messages` (`A10`); size/format validation rules.

**10. Permissions & Security**
Validate magic bytes/MIME type; enforce `I6` if referencing workspace files.

**11. Error Handling & Edge Cases**
- Selected model lacks vision capability: route via `A6` to vision-capable model or return clear capability error.
- Unsupported format or oversized image: reject with `400`/`413`.

**12. Dependencies**
Hard: `A6`, `L2`. Optional: `H2`, `J2`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for max image upload size and resolution.

**14. Acceptance Criteria**
- `AC-J1-001`: Given a valid PNG screenshot and a vision-capable model, when submitted in Chat, then the backend encodes and routes the image to the provider and returns a relevant response.
- `AC-J1-002`: Given a text-only model with no vision-capable fallback, when an image is submitted, then the system returns a clear capability mismatch error without crashing.

**15. Verification Method**
Integration Test (`AC-J1-001`, `AC-J1-002`).

**16. Open Decisions**
- `OPEN DECISION`: Max image file size and supported format list (`PROPOSED`: PNG/JPEG/WEBP).

---

#### J2 — Vision

**1. Overview**
Analytical interpretation of visual inputs—identifying UI elements, reading embedded text/OCR, inspecting layouts, and analyzing `D6` browser screenshots.

**2. Objective**
Supports visual debugging, UI inspection, and OCR-assisted workflows.

**3. User Stories**
- As an agent, I want to analyze screenshots from `D6` Browser Automation or user uploads, so that I can inspect layouts and read visible text.

**4. Functional Requirements**
- `FR-J2-001`: Vision tasks shall route through `A6` to models advertising `vision` capability (`L2`).
- `FR-J2-002`: Vision analysis results shall be returned as structured observations usable by `A1` reasoning.

**5. Inputs**
Image input (`J1`) or screenshot (`D6`), analysis prompt.

**6. Outputs**
Visual analysis text/structured findings in `A1` / `A10`.

**7. Expected Workflow**
1. `J1` or `D6` supplies image.
2. `A6` selects vision-capable model.
3. `L2` invokes model and returns visual observations.

**8. System Components & Interactions**
Image Input (`J1`), Browser Automation (`D6`), Provider Router (`A6`), Document Processing (`J7`).

**9. Data Requirements**
Uses `J1` / `G5` image references.

**10. Permissions & Security**
Images from untrusted websites (`D6`) may contain visual prompt injections and remain subject to `I10` tool gates.

**11. Error Handling & Edge Cases**
- Corrupted image: return decode/validation error.

**12. Dependencies**
Hard: `J1`, `A6`, `L2`. Optional: `D6`, `J7`.

**13. Constraints & Limitations**
Accuracy depends on selected vision model.

**14. Acceptance Criteria**
- `AC-J2-001`: Given a screenshot containing visible text and UI controls, when analyzed via Vision, then the response accurately references the visible content via a vision-capable model.

**15. Verification Method**
Integration Test (`AC-J2-001`).

**16. Open Decisions**
- `CONFIRMED`: Do not assume all providers support vision identically (`Part IV 4.10`).

---

#### J3 — Image Generation

**1. Overview**
Generating images through compatible image-generation providers or tools and storing outputs as tracked `G5` artifacts.

**2. Objective**
Supports generating diagrams, illustrations, or concept art inside agent workflows.

**3. User Stories**
- As a user, I want an agent to generate concept images and save them as artifacts, so that I can preview and download them from the Dashboard.

**4. Functional Requirements**
- `FR-J3-001`: Image generation requests shall route to providers/tools supporting image generation (`L2`, `D1`).
- `FR-J3-002`: Generated images shall be saved via `G5` (Artifact Management) and tracked in `K5` (Token & Cost Tracking).

**5. Inputs**
Generation prompt, optional size/style parameters, target provider/tool.

**6. Outputs**
Saved image `artifacts` record (`G5`), `K5` cost record, UI preview.

**7. Expected Workflow**
1. Agent or user invokes image generation tool/adapter.
2. Backend calls configured provider (`L2`).
3. Saves returned image to Artifact Storage (`G5`) and logs cost (`K5`).

**8. System Components & Interactions**
Provider Adapters (`L2`), Tool Registry (`D1`), Artifact Management (`G5`), Token & Cost Tracking (`K5`).

**9. Data Requirements**
`artifacts` row (`G5`) + `K5` cost entry.

**10. Permissions & Security**
Subject to `D9` tool permissions and `W42` Compute Budget; generated assets used in-world still require `Section 9.5–9.6` validation.

**11. Error Handling & Edge Cases**
- Provider content-policy rejection or timeout: return structured error without creating empty artifact.

**12. Dependencies**
Hard: `L2` / `D1`, `G5`. Optional: `K5`, `W42`.

**13. Constraints & Limitations**
Requires an image-generation-capable provider.

**14. Acceptance Criteria**
- `AC-J3-001`: Given a configured image-generation provider, when an agent generates an image, then the resulting file is stored in Artifact Storage (`G5`) and cost is recorded (`K5`).

**15. Verification Method**
Integration Test (`AC-J3-001`).

**16. Open Decisions**
- `PROPOSED`: Standardize output storage format as PNG in Artifact Storage.

---

#### J4 — Audio Input

**1. Overview**
Accepting recorded or uploaded audio files in sessions/channels for transcription (`J5`) or direct audio-capable model processing.

**2. Objective**
Enables voice interaction and processing of audio recordings.

**3. User Stories**
- As a user, I want to upload or record an audio clip in Chat or Telegram, so that Craftoria can transcribe and act on it.

**4. Functional Requirements**
- `FR-J4-001`: The system shall accept supported audio formats (`WAV`, `OGG`, `MP3`, `M4A`, `PROPOSED`) within configured size/duration limits.
- `FR-J4-002`: Audio inputs shall route either to a native audio-capable model (`L2`) or through `J5` (Speech-to-Text).

**5. Inputs**
Audio bytes/file, MIME type, duration metadata.

**6. Outputs**
Validated audio attachment routed to `J5` or `L2`.

**7. Expected Workflow**
1. User records/uploads audio via `H2` or `H5`–`H7`.
2. Backend validates format and size.
3. Dispatches to `J5` or native audio model (`A6`).

**8. System Components & Interactions**
Chat Interface (`H2`), Channels (`H5`–`H7`), Speech-to-Text (`J5`), Provider Router (`A6`).

**9. Data Requirements**
Audio attachment reference in `messages` (`A10`).

**10. Permissions & Security**
Enforce file size/format validation to prevent DoS.

**11. Error Handling & Edge Cases**
- Unsupported codec or empty audio: return `400` validation error.

**12. Dependencies**
Hard: `H3`. Optional: `J5`, `L2`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for max audio file size/duration.

**14. Acceptance Criteria**
- `AC-J4-001`: Given a valid audio upload within size limits, when submitted, then it is accepted and routed to `J5` or an audio-capable provider; oversized/unsupported files return a clear validation error.

**15. Verification Method**
Integration Test (`AC-J4-001`).

**16. Open Decisions**
- `OPEN DECISION`: Max audio upload size/duration and supported codec list.

---

#### J5 — Speech-to-Text

**1. Overview**
Transcribing spoken audio inputs (`J4`) into text for downstream agent reasoning (`A1`) and history (`A10`).

**2. Objective**
Allows voice inputs to work with any text-based LLM regardless of whether the LLM supports native audio.

**3. User Stories**
- As a user, I want my voice messages transcribed accurately into text, so that any configured LLM can execute my request.

**4. Functional Requirements**
- `FR-J5-001`: Speech-to-Text shall transcribe `J4` audio using a configured cloud or local STT provider (`L2`).
- `FR-J5-002`: The resulting transcript shall be persisted in `A10` (Conversation History) and passed to `A1`.

**5. Inputs**
Validated audio (`J4`), language hint (optional), STT provider config (`L5`).

**6. Outputs**
Transcribed text string, `K5` usage/cost record, `A10` message update.

**7. Expected Workflow**
1. `J4` supplies audio.
2. Backend invokes configured STT adapter.
3. Stores transcript in `messages` (`A10`) and forwards to `A1`.

**8. System Components & Interactions**
Audio Input (`J4`), Provider Adapters (`L2`), Conversation History (`A10`), Token & Cost Tracking (`K5`).

**9. Data Requirements**
Transcript text saved in `messages`.

**10. Permissions & Security**
Audio/transcripts subject to `I4` secret rules and `I10` if sourced externally.

**11. Error Handling & Edge Cases**
- No STT provider configured or STT fails: return clear error without silently dropping user's audio submission.

**12. Dependencies**
Hard: `J4`, `L2`, `A10`.

**13. Constraints & Limitations**
Requires configured STT provider or local STT binary.

**14. Acceptance Criteria**
- `AC-J5-001`: Given a valid spoken audio file and a configured STT adapter, when processed, then the transcript is saved in `A10` and passed to the agent for response.

**15. Verification Method**
Integration Test (`AC-J5-001`).

**16. Open Decisions**
- `PROPOSED`: Support both cloud STT APIs and local Whisper-compatible endpoints.

---

#### J6 — Text-to-Speech

**1. Overview**
Converting generated agent text into spoken audio via compatible TTS services or local engines.

**2. Objective**
Supports accessibility and hands-free audio playback of agent responses.

**3. User Stories**
- As a user, I want to optionally listen to agent responses as spoken audio, so that I can consume summaries hands-free.

**4. Functional Requirements**
- `FR-J6-001`: When requested/enabled and a TTS provider is configured, the backend shall synthesize response text into `OGG`/`WAV`/`MP3` audio (`PROPOSED`).
- `FR-J6-002`: If no TTS provider is configured, text responses shall still succeed without error.

**5. Inputs**
Text content, voice/format config (`L5`), TTS provider (`L2`).

**6. Outputs**
Audio stream or `G5` audio artifact, `K5` usage record.

**7. Expected Workflow**
1. User or channel requests TTS output.
2. Backend invokes TTS adapter (`L2`).
3. Streams or stores audio artifact (`G5`) and delivers to client.

**8. System Components & Interactions**
Provider Adapters (`L2`), Artifact Management (`G5`), Web UI (`H1`), Channels (`H5`–`H7`), Cost Tracking (`K5`).

**9. Data Requirements**
Optional audio `artifacts` row (`G5`).

**10. Permissions & Security**
Do not synthesize raw secrets (`I4`).

**11. Error Handling & Edge Cases**
- TTS provider fails: deliver text response and show non-blocking TTS error notice.

**12. Dependencies**
Hard: `L2`. Optional: `G5`, `K5`, `H1`.

**13. Constraints & Limitations**
Optional capability; text output is always primary.

**14. Acceptance Criteria**
- `AC-J6-001`: Given a configured TTS adapter, when TTS synthesis is requested for an agent reply, then playable audio is returned; when no TTS adapter is configured, text delivery still succeeds.

**15. Verification Method**
Integration Test (`AC-J6-001`).

**16. Open Decisions**
- `OPEN DECISION`: Default TTS format (`OGG` vs. `WAV` vs. `MP3`) and local TTS engine support.

---

#### J7 — Document Processing

**1. Overview**
Extraction and structured parsing of text, tables, and metadata from supported document formats (e.g., PDF, Markdown, CSV, JSON, plain text).

**2. Objective**
Lets agents ingest, summarize, and query real-world documents stored in workspaces or uploaded in Chat.

**3. User Stories**
- As a user, I want to upload or reference a PDF/CSV/Markdown document and ask the agent to summarize or extract data from it, so that I don't have to convert files manually.

**4. Functional Requirements**
- `FR-J7-001`: Document Processing shall extract text/structure from supported formats within configured size/page bounds.
- `FR-J7-002`: Extracted document text shall be tagged as untrusted content per `I10` when sourced from external/uploaded files.

**5. Inputs**
Document file path (`I6`-validated) or upload bytes, format type.

**6. Outputs**
Extracted text/chunks usable in `A4` Context Management or saved as `G5` artifact.

**7. Expected Workflow**
1. User uploads or references document.
2. Backend validates format, size, and `I6` workspace boundary.
3. Parser extracts text (optionally falling back to `J2` Vision for scanned pages if configured).
4. Wraps output per `I10` and supplies to `A4`.

**8. System Components & Interactions**
Workspace Manager (`G1`, `G6`), Context Management (`A4`), Security (`I6`, `I10`), Vision (`J2`).

**9. Data Requirements**
Temporary/cached extracted text; file size/page limits.

**10. Permissions & Security**
Protect against zip-bomb/parser DoS; isolate extracted text per `I10`.

**11. Error Handling & Edge Cases**
- Password-protected, corrupted, or unsupported document: return clear structured error.

**12. Dependencies**
Hard: `I6`, `I10`, `A4`. Optional: `J2`, `G6`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for max document size/page count and exact MVP format list.

**14. Acceptance Criteria**
- `AC-J7-001`: Given a valid PDF/Markdown/CSV document within size limits, when processed, then readable text is extracted and passed to `A4` wrapped as untrusted content (`I10`).

**15. Verification Method**
Integration Test (`AC-J7-001`), Security Test (`I10` / malformed file handling).

**16. Open Decisions**
- `OPEN DECISION`: Exact MVP supported document formats and size/page limits.

---

### K. Observability & Reliability

#### K1 — Distributed Tracing

**1. Overview**
End-to-end span and correlation tracing (`tracing` crate, `correlation_id`, `causation_id` per `Section 5.4`) across gateway, runtime, subagents, tools, providers, and World Event Adapter.

**2. Objective**
Enables tracing a request's full execution tree and diagnosing latency or failures across async Tokio tasks.

**3. User Stories**
- As a developer, I want every task, subagent, tool call, and world event linked by `correlation_id`, so that I can trace end-to-end execution paths.

**4. Functional Requirements**
- `FR-K1-001`: Every incoming request/task shall generate or propagate a `correlation_id` and `causation_id` (`Section 5.4`) across all spawned Tokio tasks and events.
- `FR-K1-002`: Key execution spans (provider call, tool execution, subagent delegation) shall record start time, duration, and status.

**5. Inputs**
Request headers/context, internal Tokio spans, `Section 5.4` event metadata.

**6. Outputs**
Structured `tracing` spans and queryable trace timeline in `K9` (Debugging UI).

**7. Expected Workflow**
1. Gateway (`H3`) assigns/extracts `correlation_id`.
2. `tracing` instruments async spans across Agent Runtime, Tools, Subagents, and World Event Adapter.
3. Span records exported to structured logs (`K2`) / trace store (`K9`).

**8. System Components & Interactions**
`tracing` (`Section 2.1`), Gateway (`H3`), Agent Runtime (`A1`), Multi-Agent (`E9`), Event System (`Section 5.4`), Debugging UI (`K9`).

**9. Data Requirements**
`correlation_id` and `causation_id` fields on all events (`Section 5.4`) and `task_events`.

**10. Permissions & Security**
Trace fields must never include raw secrets (`I4`).

**11. Error Handling & Edge Cases**
- Missing incoming correlation ID: generate a new UUID automatically.

**12. Dependencies**
Hard: `tracing`, `Section 5.4` Event Model.

**13. Constraints & Limitations**
Tracing overhead must remain minimal on low-end devices.

**14. Acceptance Criteria**
- `AC-K1-001`: Given a task that spawns a subagent (`E1`) and executes a tool (`A3`), when inspected in `K9` or `K2`, then the parent task, subagent run, tool execution, and emitted world event all share the same root `correlation_id`.

**15. Verification Method**
Integration Test (`AC-K1-001`).

**16. Open Decisions**
- `PROPOSED`: Store summarized span timings in SQLite `task_events` for `K9` without requiring an external OpenTelemetry collector in MVP.

---

#### K2 — Structured Logs

**1. Overview**
Consistent, machine-readable structured logging (`tracing` JSON/key-value format) across all backend modules.

**2. Objective**
Supports filtering, searching, and diagnosing issues in both Local and Docker Compose deployments.

**3. User Stories**
- As an operator, I want structured logs filterable by level, module, and `task_id`, so that I can quickly isolate failures.

**4. Functional Requirements**
- `FR-K2-001`: All backend components shall emit structured logs via `tracing` with timestamp, severity level, target module, and correlation/task IDs.
- `FR-K2-002`: All log output shall pass through `I4` secret redaction before writing to stdout, file, or UI.

**5. Inputs**
`tracing` events, log level configuration (`L5`).

**6. Outputs**
Structured log streams (stdout/file) and searchable log entries in Dashboard (`Section 7.3`) / `K9`.

**7. Expected Workflow**
1. Component emits `tracing` event.
2. Formatter applies `I4` redaction and outputs structured fields.
3. Written to configured sink(s) and surfaced in `K9`.

**8. System Components & Interactions**
`tracing`, Configuration (`L5`), Secret Management (`I4`), Debugging UI (`K9`).

**9. Data Requirements**
Log level config; optional bounded log ring/file retention (`OPEN DECISION`).

**10. Permissions & Security**
**Zero secrets/credentials in logs** (`I4`, `Part IV 4.11`).

**11. Error Handling & Edge Cases**
- Log file sink unwritable: fall back to stderr without crashing the runtime.

**12. Dependencies**
Hard: `tracing`, `I4`, `L5`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for log rotation/retention size.

**14. Acceptance Criteria**
- `AC-K2-001`: Given a runtime operation involving a registered API key, when structured logs are emitted at `DEBUG`/`INFO`/`ERROR`, then logs contain structured `task_id`/module fields and zero plaintext occurrences of the API key.

**15. Verification Method**
Security Test (`AC-K2-001`), Unit Test (`AC-K2-001`).

**16. Open Decisions**
- `OPEN DECISION`: Default log retention/rotation limits.

---

#### K3 — Error Tracking

**1. Overview**
Centralized capture, classification, and persistence of runtime errors (provider timeouts, rate limits, tool errors, DB errors, asset load errors).

**2. Objective**
Ensures errors are never silently dropped and always surface with actionable context (`Section 4.2–4.3`).

**3. User Stories**
- As a user, I want failed tasks and system errors categorized clearly in the Dashboard, so that I know whether an error was a provider timeout, permission denial, or tool bug.

**4. Functional Requirements**
- `FR-K3-001`: Errors shall be classified by category (`provider`, `tool`, `permission`, `validation`, `storage`, `network`, `internal`) and linked to `task_id` / `correlation_id`.
- `FR-K3-002`: Critical/task-ending errors shall persist in `task_events` / error store and trigger `H8` notifications where applicable.

**5. Inputs**
Rust `Result::Err` / domain errors across modules.

**6. Outputs**
Classified error records, `K2` log entries, `H8` alerts, `K9` error list.

**7. Expected Workflow**
1. Component encounters error.
2. Maps to typed Craftoria error category and redacts secrets (`I4`).
3. Persists error summary and updates task/system state (`FAILED` if terminal).

**8. System Components & Interactions**
All backend domains, Retry (`F8`), Fallback (`A7`), Debugging UI (`K9`), Notifications (`H8`).

**9. Data Requirements**
Error code, category, redacted message, `task_id`, `correlation_id`, timestamp.

**10. Permissions & Security**
Scrub secrets (`I4`) and internal host paths where inappropriate for UI.

**11. Error Handling & Edge Cases**
- Cascading failures: preserve root cause error alongside downstream impact.

**12. Dependencies**
Hard: `K2`, `I4`. Optional: `K9`, `H8`.

**13. Constraints & Limitations**
Must never convert a fatal error into a `COMPLETED` task (`Section 4.2`).

**14. Acceptance Criteria**
- `AC-K3-001`: Given a simulated provider timeout exhausting retries, when recorded by Error Tracking, then it is classified under `provider`/`timeout`, linked to the `task_id`, and surfaced in `K9`.

**15. Verification Method**
Integration Test (`AC-K3-001`).

**16. Open Decisions**
- `CONFIRMED`: Never report failed tasks as succeeded (`Section 4.2`).

---

#### K4 — Runtime Monitoring

**1. Overview**
Real-time visibility into backend operational health: active tasks, running subagents, active processes (`D4`), WebSocket connections, and system resource indicators.

**2. Objective**
Allows operators to spot resource pressure, stuck tasks, or high concurrency early (`Section 10.3`).

**3. User Stories**
- As an operator, I want to view active tasks, running subagents, and memory/CPU indicators in the Dashboard, so that I can keep Craftoria healthy on my hardware.

**4. Functional Requirements**
- `FR-K4-001`: The backend shall track active task count, active subagent count, active child processes, and connected WebSocket clients.
- `FR-K4-002`: Runtime metrics shall be queryable via API and displayed in Control Dashboard (`K9`).

**5. Inputs**
Internal counters from Agent Runtime, Scheduler, Process Manager, Gateway.

**6. Outputs**
Runtime metrics snapshot via REST/WebSocket.

**7. Expected Workflow**
1. Runtime updates atomic counters on task/process/WS lifecycle events.
2. Dashboard polls or subscribes to periodic metrics snapshots.

**8. System Components & Interactions**
Agent Runtime, Process Management (`D4`), Gateway (`H3`, `H4`), Health Checks (`K8`), Debugging UI (`K9`).

**9. Data Requirements**
In-memory atomic counters + optional periodic resource samples.

**10. Permissions & Security**
Authenticated operator access only (`I8`, `I9`).

**11. Error Handling & Edge Cases**
- OS process metric lookup unsupported on platform: omit unavailable OS metric cleanly without failing endpoint.

**12. Dependencies**
Hard: `H3`. Optional: `D4`, `K8`, `K9`.

**13. Constraints & Limitations**
Must impose minimal CPU/RAM overhead (`Section 10.3`).

**14. Acceptance Criteria**
- `AC-K4-001`: Given 2 active tasks and 1 connected WebSocket client, when the runtime metrics endpoint is queried, then it accurately reports 2 active tasks and 1 active WebSocket client.

**15. Verification Method**
Integration Test (`AC-K4-001`).

**16. Open Decisions**
- `PROPOSED`: Sample interval for runtime metrics (`OPEN DECISION — Target value requires confirmation.`).

---

#### K5 — Token & Cost Tracking

**1. Overview**
Persistent accounting of prompt/completion/cached tokens and estimated AI provider costs across providers, models, agents, sessions, and tasks (`Section 7.3`).

**2. Objective**
Gives users transparent cost visibility and drives `W42` (Compute Budget) enforcement.

**3. User Stories**
- As a user, I want to see how many tokens and how much estimated cost each task and agent consumed, so that I can manage my AI spend.

**4. Functional Requirements**
- `FR-K5-001`: Every provider call (`L2`) shall record input tokens, output tokens, model ID, provider ID, `task_id`, `session_id`, and estimated cost in SQLite.
- `FR-K5-002`: When a provider omits token counts, the system shall mark usage as `estimated` rather than fabricating exact provider billing.

**5. Inputs**
Provider response usage metadata (`L2`), configured model pricing table (`L5`).

**6. Outputs**
Persisted usage records, aggregated Dashboard cost reports (`Section 7.3`), and `W42` budget updates.

**7. Expected Workflow**
1. `L2` completes model call and extracts usage metadata.
2. Computes estimated cost from `models` pricing config.
3. Persists usage row in SQLite and notifies `W42` (Compute Budget).

**8. System Components & Interactions**
Provider Adapters (`L2`), Database, Control Dashboard (`H1` -> *Costs*), Compute Budget (`W42`), Data Export (`M8`).

**9. Data Requirements**
Usage records (usage_id, task_id, session_id, agent_id, provider_id, model_id, input_tokens, output_tokens, estimated_cost, is_estimated, timestamp); owned by Observability/Agent domain.

**10. Permissions & Security**
Must remain completely separate from `W29` (XP) and `W32` (Mana).

**11. Error Handling & Edge Cases**
- Missing pricing config for a custom/local model (e.g., Ollama): record token counts with `cost = 0` or `unknown` cleanly.

**12. Dependencies**
Hard: `L2`, `A6`. Optional: `W42`, `M8`.

**13. Constraints & Limitations**
Cost figures are estimates unless reconciled with provider billing; local models (Ollama) incur zero API fee.

**14. Acceptance Criteria**
- `AC-K5-001`: Given a completed model call returning token usage, when persisted, then the Dashboard *Costs* view and `W42` reflect the exact recorded tokens and estimated cost; local models with zero pricing record tokens without error.

**15. Verification Method**
Unit Test (cost calculation), Integration Test (`AC-K5-001`).

**16. Open Decisions**
- `PROPOSED`: Ship editable default pricing table for major cloud models.

---

#### K6 — Task Recovery

**1. Overview**
Startup and runtime recovery of tasks interrupted by crashes, restarts, or transient outages (`Section 2.3`, `Section 4.3`).

**2. Objective**
Ensures long-running agent work survives restarts and container replacements (`Section 10.2`).

**3. User Stories**
- As a user, I want interrupted tasks to be recovered or cleanly resumable after a backend restart, so that work is not lost.

**4. Functional Requirements**
- `FR-K6-001`: On backend startup, the runtime shall scan `tasks` and `subagent_runs` in SQLite for non-terminal `RUNNING` states left behind by an unclean shutdown.
- `FR-K6-002`: According to recovery policy (`PROPOSED`: auto-resume idempotent steps or transition to `PAUSED` for user review), the system shall reconcile state without duplicating side effects or progression rewards (`Section 5.4`).

**5. Inputs**
Persisted `tasks`, `task_events` (`K7`), `G7` checkpoints on startup.

**6. Outputs**
Recovered/resumed or safely `PAUSED`/`FAILED` tasks + `K2` recovery logs.

**7. Expected Workflow**
1. Backend starts and initializes SQLite (`K7`).
2. Recovery scanner finds orphaned `RUNNING` tasks.
3. Reconciles pending approvals (`I3`), cleans stale process locks, and resumes or marks `PAUSED` with `H8` notice.

**8. System Components & Interactions**
Agent Runtime, Persistent Task State (`K7`), Persistent Job State (`F7`), Event System (`Section 5.4`), Notifications (`H8`).

**9. Data Requirements**
Reads `tasks`, `task_events`, `subagent_runs`, `approvals`.

**10. Permissions & Security**
Tasks in `AWAITING_APPROVAL` remain paused for approval after restart (never auto-approved).

**11. Error Handling & Edge Cases**
- Non-recoverable corrupt state: mark `FAILED` with clear explanation (`K3`) and preserve partial artifacts (`G5`).

**12. Dependencies**
Hard: `K7`, `F7`, `E7`. Optional: `G7`, `H8`.

**13. Constraints & Limitations**
Must be idempotent (`Section 5.4`).

**14. Acceptance Criteria**
- `AC-K6-001`: Given a task in `RUNNING` or `AWAITING_APPROVAL` state when the backend process is terminated and restarted, then on startup the task is still present in SQLite and either resumes cleanly (`RUNNING`) or remains `AWAITING_APPROVAL` without duplicating completed steps.

**15. Verification Method**
Integration Test (`AC-K6-001`), End-to-End Test (`Section 10.2` restart scenario).

**16. Open Decisions**
- `OPEN DECISION`: Default recovery policy on restart (auto-resume vs. pause-for-confirmation for tasks with non-idempotent tools).

---

#### K7 — Persistent Task State

**1. Overview**
Authoritative SQLite persistence of all tasks (`tasks`) and immutable state-transition history (`task_events`) (`Section 1.2 #2`, `Section 5.2–5.3`).

**2. Objective**
Guarantees that backend database state is the single source of truth for all task execution.

**3. User Stories**
- As the system architect, I want every task state transition persisted atomically in SQLite, so that UI, World View, and recovery always see true state.

**4. Functional Requirements**
- `FR-K7-001`: Every task creation and lifecycle transition (`Section 4.2`) shall be committed atomically to `tasks` and `task_events` in SQLite.
- `FR-K7-002`: World Simulation and Presentation layers shall have **read-only** visibility into task state and must never mutate `tasks`.

**5. Inputs**
Task creation/transition requests from Agent Runtime (`A1`, `E7`, `M4`).

**6. Outputs**
Committed `tasks` / `task_events` rows, emitted `Section 5.4` events.

**7. Expected Workflow**
1. Agent Runtime requests state transition.
2. Executes SQLite transaction updating `tasks` and appending `task_events`.
3. Emits event on Event Bus after commit.

**8. System Components & Interactions**
Agent Domain (`Section 5.3`), Database (SQLx/SQLite), Event System, World Event Adapter.

**9. Data Requirements**
`tasks` and `task_events` tables in SQLite WAL mode (`Section 5.1–5.2`).

**10. Permissions & Security**
Owned exclusively by Agent Domain (`Section 5.3`).

**11. Error Handling & Edge Cases**
- DB write failure: do not emit success event; retry transient `SQLITE_BUSY` or fail cleanly.

**12. Dependencies**
Hard: `Section 5.1` SQLite/SQLx.

**13. Constraints & Limitations**
Single-writer SQLite WAL concurrency must be managed cleanly.

**14. Acceptance Criteria**
- `AC-K7-001`: Given a task created and transitioned through `PLANNING` -> `RUNNING` -> `COMPLETED`, when the database is queried after restart, then `tasks` shows `COMPLETED` and `task_events` contains the full ordered transition history.

**15. Verification Method**
Integration Test (`AC-K7-001`).

**16. Open Decisions**
- `CONFIRMED`: Agent Domain owns task and execution state in SQLite (`Section 5.3`).

---

#### K8 — Health Checks

**1. Overview**
Liveness and readiness probes reporting health of the Craftoria backend, SQLite, AI providers, MCP servers, and channels (`Section 12.4`).

**2. Objective**
Supports Docker Compose health checks and fast operator troubleshooting.

**3. User Stories**
- As a self-hosted operator, I want Docker and the Dashboard to check backend and subsystem health, so that I know immediately if SQLite or an AI provider is down.

**4. Functional Requirements**
- `FR-K8-001`: Gateway (`H3`) shall expose a lightweight `/health` liveness endpoint returning `200 OK` when the Rust process and SQLite are operational—even if no AI provider is configured (`Section 1.2 #10`).
- `FR-K8-002`: A detailed readiness/component-health endpoint (authenticated `I8`) shall report per-subsystem status (`database`, `providers`, `mcp_servers`, `channels`).

**5. Inputs**
Health probe requests (Docker, Dashboard, CLI).

**6. Outputs**
JSON health status (`healthy` / `degraded` / `unhealthy`) and HTTP status code.

**7. Expected Workflow**
1. Probe hits `/health` or `/api/health/details`.
2. Backend runs quick SQLite `SELECT 1` and reads cached/on-demand subsystem statuses.
3. Returns structured health payload.

**8. System Components & Interactions**
Gateway (`H3`), Database, Provider Router (`A6`), MCP (`D7`), Channels (`H5`–`H7`), Docker Compose (`Section 12.4`).

**9. Data Requirements**
Transient health status cache.

**10. Permissions & Security**
Unauthenticated `/health` must expose only minimal liveness status (no provider URLs, counts, or internal paths); detailed health requires `I8` auth.

**11. Error Handling & Edge Cases**
- External provider unreachable: `/health` remains `200` (app is alive), detailed status marks that provider `degraded`/`unreachable`.

**12. Dependencies**
Hard: `H3`, `Section 5.1` SQLite.

**13. Constraints & Limitations**
Health checks must have tight timeouts so probes never hang.

**14. Acceptance Criteria**
- `AC-K8-001`: Given a running Craftoria container with healthy SQLite and zero AI providers configured, when `/health` is queried, then it returns `200 OK`.

**15. Verification Method**
Integration Test (`AC-K8-001`), End-to-End Test (Docker healthcheck).

**16. Open Decisions**
- `CONFIRMED`: Health checks required (`Section 12.4`); system must open without AI provider (`Section 1.2 #10`).

---

#### K9 — Debugging UI

**1. Overview**
Diagnostic views in Control Dashboard (`H1`) for inspecting task timelines, `K1` traces, `D11` tool calls, `K2` logs, `K3` errors, `E9` subagent trees, and world-event mappings.

**2. Objective**
Gives developers and advanced users full observability without needing CLI/log-file SSH access.

**3. User Stories**
- As a developer, I want to inspect a failed task's trace, tool inputs/outputs, and error stack in the Dashboard, so that I can diagnose issues quickly.

**4. Functional Requirements**
- `FR-K9-001`: Debugging UI shall render filterable views for `K2` logs, `K3` errors, `D11` tool executions, and `K1` correlation traces.
- `FR-K9-002`: All displayed payloads shall be secret-redacted (`I4`).

**5. Inputs**
User filter criteria (`task_id`, `correlation_id`, level, time range), backend query APIs.

**6. Outputs**
Interactive diagnostic timelines, expandable JSON payloads, and trace trees in Svelte 5 UI.

**7. Expected Workflow**
1. User opens Logs/Debugging tab in Control Dashboard.
2. Frontend queries filtered diagnostic endpoints (`H3`).
3. Renders timeline/table with drill-down into individual events.

**8. System Components & Interactions**
Control Dashboard (`H1`), Gateway (`H3`), Observability (`K1`–`K4`, `K7`), Execution Logs (`D11`), Audit Logs (`I7`).

**9. Data Requirements**
Reads `task_events`, `tool_executions`, `subagent_runs`, `audit_logs`, and structured logs.

**10. Permissions & Security**
Authenticated access (`I8`); `I4` redaction enforced on backend before sending to UI.

**11. Error Handling & Edge Cases**
- Large log sets: paginate/virtualize so browser does not freeze.

**12. Dependencies**
Hard: `H1`, `H3`, `K1`–`K3`, `D11`, `I4`.

**13. Constraints & Limitations**
Must work independently of World View (`Section 7.5`).

**14. Acceptance Criteria**
- `AC-K9-001`: Given a completed or failed task with 3 tool calls and 1 subagent, when the user opens it in Debugging UI, then the UI displays the chronological trace, redacted tool inputs/outputs, and final status.

**15. Verification Method**
Visual/UI Test (`AC-K9-001`), End-to-End Test (`AC-K9-001`).

**16. Open Decisions**
- `CONFIRMED`: Logs and diagnostic inspection are core Control Dashboard views (`Section 7.3`).

---

### L. Extensibility & Developer Platform

#### L1 — Plugin System & Lifecycle

**1. Overview**
Extensibility framework supporting third-party or custom plugins through explicit lifecycle phases: install, validate, initialize, activate, execute, deactivate, update, and remove.

**2. Objective**
Allows extending Craftoria with new tools, integrations, or behaviors without modifying core Rust code (`Section 6.3`).

**3. User Stories**
- As a user, I want to install, enable, disable, and remove plugins safely in the Dashboard, so that I can extend Craftoria while keeping untrusted plugins isolated.

**4. Functional Requirements**
- `FR-L1-001`: Plugins shall follow an explicit state lifecycle (`installed` -> `validated` -> `active` / `disabled` -> `removed`).
- `FR-L1-002`: Installing a plugin shall **never** auto-activate or auto-grant permissions (`Section 6.3`); explicit validation and user permission approval (`I1`, `I3`) are required.

**5. Inputs**
Plugin package/manifest, lifecycle commands, declared permission requests.

**6. Outputs**
Persisted plugin registry state, registered plugin tools in `D1` (when active), `I7` audit events.

**7. Expected Workflow**
1. User installs plugin.
2. Backend validates manifest, compatibility, and declared permissions.
3. User reviews permissions and activates plugin.
4. Plugin initializes inside `I5` sandbox and registers capabilities (`D1`).
5. On deactivate/remove, cleanly unregisters tools and stops plugin processes.

**8. System Components & Interactions**
Plugin Manager, Tool Registry (`D1`), Security (`I1`, `I3`, `I5`, `I7`), Extension SDK (`L7`).

**9. Data Requirements**
Plugin manifest & lifecycle state stored in SQLite + plugin files on disk.

**10. Permissions & Security**
**Never implicitly trusted** (`Section 6.3`); subject to `I5` sandbox and `I1`–`I3` permissions.

**11. Error Handling & Edge Cases**
- Plugin crash or incompatible SDK version: isolate failure, disable plugin, and keep core Craftoria runtime healthy.

**12. Dependencies**
Hard: `D1`, `I1`, `I3`, `I5`, `I7`, `L7`.

**13. Constraints & Limitations**
`OPEN DECISION`: Plugin trust, signing, and distribution policy (`Section 15`), plus concrete plugin runtime format (WASM vs. out-of-process RPC).

**14. Acceptance Criteria**
- `AC-L1-001`: Given a newly installed plugin requesting filesystem write access, when installation completes, then the plugin remains inactive until validated and explicitly approved/enabled by the user.
- `AC-L1-002`: Given an active plugin that crashes during execution, when the failure occurs, then the plugin is deactivated/isolated without crashing the Rust backend.

**15. Verification Method**
Security Test (`AC-L1-001`), Integration Test (`AC-L1-002`).

**16. Open Decisions**
- `OPEN DECISION`: Plugin trust/signing policy (`Section 15`) and plugin execution host technology.

---

#### L2 — Provider Adapters & Custom Providers

**1. Overview**
Uniform Rust adapter interface abstracting built-in AI providers (OpenAI, Anthropic, OpenAI-compatible, Ollama) and user-defined custom providers (`Section 2.2`).

**2. Objective**
Decouples the Agent Runtime from any single AI vendor and supports local + cloud + custom endpoints uniformly.

**3. User Stories**
- As a user, I want to add my local Ollama instance, cloud OpenAI/Anthropic keys, or a custom OpenAI-compatible endpoint, so that agents can use any of them seamlessly.

**4. Functional Requirements**
- `FR-L2-001`: Every provider adapter shall implement a common Rust trait declaring supported capabilities (`streaming`, `tool_calling`, `vision`, `audio`, `image_gen`) and normalizing requests, responses, errors, and token usage (`K5`).
- `FR-L2-002`: Users shall be able to configure custom providers (base URL, auth header/secret ref `I4`, model list, capability flags) via Dashboard or `L5` config.

**5. Inputs**
Normalized model request (`A4` messages, `D1` tool schemas), provider config, secret ref (`I4`).

**6. Outputs**
Normalized response/stream chunks (`A8`), token usage (`K5`), or classified error (`K3`).

**7. Expected Workflow**
1. `A6` selects adapter + model.
2. Adapter resolves API key from `I4` in memory.
3. Sends HTTP request via `Reqwest`.
4. Normalizes response/stream/errors back to Agent Runtime.

**8. System Components & Interactions**
Provider Router (`A6`), `Reqwest`, Secret Management (`I4`), Token & Cost Tracking (`K5`), Configuration (`L5`).

**9. Data Requirements**
`providers` and `models` entities in SQLite/`L5`.

**10. Permissions & Security**
API keys injected via `I4` only at request time; SSRF/URL validation on custom provider endpoints (`PROPOSED`).

**11. Error Handling & Edge Cases**
- Unsupported capability requested from adapter: return explicit capability error before calling external API.
- Malformed provider JSON: classify as `provider` error (`K3`).

**12. Dependencies**
Hard: `Reqwest`, `Serde`, `I4`, `L5`. Used by `A6`, `A7`, `A8`, `K5`.

**13. Constraints & Limitations**
Must not assume identical wire formats or feature parity across providers (`Part IV 4.10`).

**14. Acceptance Criteria**
- `AC-L2-001`: Given a custom OpenAI-compatible provider configured with base URL and `I4` secret, when an agent sends a chat request, then the adapter normalizes the request/response and records token usage in `K5`.

**15. Verification Method**
Integration Test (`AC-L2-001`), Unit Test (adapter normalization).

**16. Open Decisions**
- `CONFIRMED`: OpenAI, Anthropic, OpenAI-compatible, Ollama, and Custom adapters (`Section 2.2`).

---

#### L3 — API Server & OpenAI-Compatible API

**1. Overview**
Documented native Craftoria REST/WebSocket APIs plus an optional OpenAI-compatible (`/v1/chat/completions`, `/v1/models`) endpoint exposed by `H3`.

**2. Objective**
Allows external scripts, IDEs, and compatible third-party tools to invoke Craftoria agents/routing over standard HTTP.

**3. User Stories**
- As a developer, I want to point an external OpenAI-compatible client at my Craftoria instance, so that I can reuse Craftoria's agents, memory, and provider routing.

**4. Functional Requirements**
- `FR-L3-001`: `H3` shall serve documented native REST endpoints for all Craftoria domains and an OpenAI-compatible completions/models interface.
- `FR-L3-002`: All API endpoints (including OpenAI-compatible routes) shall enforce `I8` authentication, `I9` authorization, and rate limiting.

**5. Inputs**
HTTP REST or OpenAI-compatible JSON payloads, Bearer token (`I8`).

**6. Outputs**
JSON or SSE streaming responses (`A8`), `K1`/`K2` logs.

**7. Expected Workflow**
1. External client calls `/v1/chat/completions` or `/api/*`.
2. `H3` authenticates (`I8`/`I9`) and validates DTO.
3. Routes to `A6` or `A9`/`A1` and returns formatted response.

**8. System Components & Interactions**
Gateway (`H3`), Security (`I8`, `I9`), Provider Router (`A6`), Agent Runtime (`A1`).

**9. Data Requirements**
OpenAPI/API reference documentation (`Section 13.1–13.2`).

**10. Permissions & Security**
Never bypasses `I8`/`I9` or `I1`–`I3` agent permissions.

**11. Error Handling & Edge Cases**
- Unsupported OpenAI parameter: ignore cleanly or return `400` per strictness config.

**12. Dependencies**
Hard: `H3`, `I8`, `I9`, `A6`.

**13. Constraints & Limitations**
Must respect `W42` Compute Budget.

**14. Acceptance Criteria**
- `AC-L3-001`: Given an authenticated OpenAI-compatible client sending a `POST /v1/chat/completions` request, when processed by Craftoria, then it returns a valid OpenAI-formatted completion response (streaming or non-streaming).

**15. Verification Method**
Integration Test (`AC-L3-001`), Security Test (`I8` enforcement).

**16. Open Decisions**
- `PROPOSED`: Mapping between OpenAI `model` field and Craftoria `agent_id` vs. `provider/model`.

---

#### L4 — CLI

**1. Overview**
Clap-based command-line interface (`Section 2.1`) for server lifecycle, configuration, diagnostics, running tasks, and backup/restore operations.

**2. Objective**
Enables headless administration, automation scripting, and developer workflows without needing a browser.

**3. User Stories**
- As a developer/operator, I want a CLI to start Craftoria, inspect health/logs, run a task, and trigger backups, so that I can manage local and Docker deployments cleanly.

**4. Functional Requirements**
- `FR-L4-001`: The CLI shall support subcommands for server start, config validation, health/status checks, task submission/inspection, skill management (`C5`), data export (`M8`), and backup/restore (`M9`).
- `FR-L4-002`: CLI commands operating against a running instance shall authenticate via `H3`/`I8`/`H10` and support `--json` machine-readable output (`PROPOSED`).

**5. Inputs**
CLI flags/arguments, `L5` config path, auth token (`I8`).

**6. Outputs**
Formatted terminal output or JSON, exit codes (`0` success, non-zero error).

**7. Expected Workflow**
1. User invokes `craftoria <subcommand>`.
2. Clap parses and validates args.
3. Executes local admin command (e.g., backup/migrate) or calls `H3` API.
4. Prints result and exits with appropriate code.

**8. System Components & Interactions**
Clap CLI, Configuration (`L5`), Gateway (`H3`), Backup & Restore (`M9`), Health Checks (`K8`).

**9. Data Requirements**
Reads `L5` config and optional local CLI auth token.

**10. Permissions & Security**
CLI must never print raw secrets (`I4`); respects `I8`/`I9` when targeting remote/protected server.

**11. Error Handling & Edge Cases**
- Server not running for remote command: print clear connection error and non-zero exit code.

**12. Dependencies**
Hard: `Clap`, `L5`. Optional: `H3`, `M9`, `K8`.

**13. Constraints & Limitations**
Must work in both Local OS shells and inside Docker containers (`docker exec`).

**14. Acceptance Criteria**
- `AC-L4-001`: Given a valid Craftoria installation, when the operator runs the CLI config-check and backup commands, then config validation passes and a verified `M9` backup archive is produced with exit code `0`.

**15. Verification Method**
Integration Test (`AC-L4-001`).

**16. Open Decisions**
- `CONFIRMED`: Clap CLI (`Section 2.1`).

---

#### L5 — Configuration System

**1. Overview**
Centralized layered configuration using TOML + Figment (`Section 2.1`), environment variables, and SQLite `settings` (`Section 5.2`).

**2. Objective**
Provides predictable, validated configuration across local dev, desktop, and Docker Compose environments (`Section 12.4`).

**3. User Stories**
- As an operator, I want clear TOML and environment-variable configuration with startup validation, so that misconfigurations fail fast with helpful messages.

**4. Functional Requirements**
- `FR-L5-001`: Configuration shall load with deterministic precedence (`defaults < TOML file < environment variables < runtime DB settings` where applicable, `PROPOSED`).
- `FR-L5-002`: Invalid configuration types or missing required deployment fields shall fail startup with actionable field-level error messages.

**5. Inputs**
`config/*.toml`, environment variables, Dashboard `settings` updates.

**6. Outputs**
Validated strongly-typed Rust config structs, persisted `settings` rows.

**7. Expected Workflow**
1. Startup loads TOML + env via Figment.
2. Validates schema/paths/ports.
3. Merges persisted runtime `settings` from SQLite.

**8. System Components & Interactions**
Figment/TOML (`Section 2.1`), Database (`settings`), all backend modules, Control Dashboard (`H1`).

**9. Data Requirements**
`settings` table in SQLite + TOML files (`Section 2.5`).

**10. Permissions & Security**
Secrets must not be stored in plaintext config files (`I4`, `Section 12.3`).

**11. Error Handling & Edge Cases**
- Syntax error in TOML: fail startup cleanly with file/line context.

**12. Dependencies**
Hard: `TOML`, `Figment`, `Serde`.

**13. Constraints & Limitations**
Environment-variable overrides are essential for Docker Compose (`Section 12.4`).

**14. Acceptance Criteria**
- `AC-L5-001`: Given a TOML config file and an overriding environment variable, when Craftoria starts, then the environment variable takes precedence and invalid values fail startup with a clear error.

**15. Verification Method**
Unit Test (`AC-L5-001`).

**16. Open Decisions**
- `CONFIRMED`: TOML / Figment (`Section 2.1`).

---

#### L6 — Import & Export

**1. Overview**
Portable export and import of Craftoria resource definitions—agents (`E5`), roles (`E4`), skills (`C1`), workflows (`M6`), permission profiles (`I1`), and non-secret settings.

**2. Objective**
Enables sharing templates, version-controlling setups, and migrating configurations between Local and Cloud instances.

**3. User Stories**
- As a user, I want to export my custom agent roles, skills, and workflows and import them into another Craftoria instance, so that I don't have to rebuild them manually.

**4. Functional Requirements**
- `FR-L6-001`: Export shall produce versioned, schema-tagged bundles excluding all secrets (`I4`).
- `FR-L6-002`: Import shall validate bundle schema/version (`C6` for skills) and require explicit user review before activating imported permissions or overwriting existing items.

**5. Inputs**
Selected resource IDs (export) or uploaded bundle file (import).

**6. Outputs**
Portable JSON/TOML/Markdown bundle (export) or validated imported resources (import).

**7. Expected Workflow**
1. User selects resources to export -> backend serializes without secrets.
2. User uploads bundle on target instance -> backend validates schema, checks conflicts, strips/flags elevated permissions, and imports safely.

**8. System Components & Interactions**
Import/Export service, Skills (`C5`, `C6`), Workflows (`M6`), Agents (`E5`), Secret Management (`I4`), Control Dashboard (`H1`).

**9. Data Requirements**
Bundle schema version metadata; reads/writes target entity tables.

**10. Permissions & Security**
Imported resources are **untrusted until validated** (`Section 6.3`); never embed secrets (`I4`).

**11. Error Handling & Edge Cases**
- Incompatible bundle version or ID collision: prompt rename/skip/overwrite choice (`PROPOSED`).

**12. Dependencies**
Hard: `Serde`, `I4`, `C6`. Optional: `M8`.

**13. Constraints & Limitations**
Distinct from `M8` (Data Export of historical records) and `M9` (full system Backup & Restore).

**14. Acceptance Criteria**
- `AC-L6-001`: Given an exported agent+skill+workflow bundle, when imported into a clean instance, then all definitions validate cleanly, no secrets are present in the bundle, and elevated permissions require user confirmation.

**15. Verification Method**
Integration Test (`AC-L6-001`), Security Test (`AC-L6-001`).

**16. Open Decisions**
- `PROPOSED`: Standardize portable bundle format as versioned JSON/ZIP.

---

#### L7 — Extension SDK

**1. Overview**
Developer-facing Rust traits, JSON schemas, utilities, and documentation (`Section 13.2`) for building compatible Craftoria plugins (`L1`), custom tools (`D8`), and custom providers (`L2`).

**2. Objective**
Provides a stable, documented contract for extending Craftoria safely without violating architectural boundaries.

**3. User Stories**
- As an extension developer, I want typed SDK interfaces, schema helpers, and a test harness, so that my custom tool or provider integrates cleanly with Craftoria.

**4. Functional Requirements**
- `FR-L7-001`: The SDK shall define versioned contracts for tool definitions (`D8`), provider adapters (`L2`), and plugin manifests/lifecycles (`L1`).
- `FR-L7-002`: The SDK shall include validation helpers aligned with `D1` (Tool Registry) and `M7` (Tool Schema Discovery).

**5. Inputs**
Developer extension code and manifests.

**6. Outputs**
Compiled/packaged extensions compatible with Craftoria's runtime contracts.

**7. Expected Workflow**
1. Developer implements SDK trait/manifest.
2. Validates against SDK schema/test helpers.
3. Packages for `L1` / `D8` / `L2` registration.

**8. System Components & Interactions**
Extension SDK, Plugin System (`L1`), Custom Tools (`D8`), Provider Adapters (`L2`), Developer Docs (`Section 13.2`).

**9. Data Requirements**
SDK version compatibility metadata.

**10. Permissions & Security**
SDK contracts enforce declaring required permissions and risk tiers upfront; runtime still enforces `I1`–`I5`.

**11. Error Handling & Edge Cases**
- SDK version mismatch at load time: reject cleanly with clear version-compatibility error.

**12. Dependencies**
Hard: `D1`, `M7`, `L1`, `L2`, `D8`.

**13. Constraints & Limitations**
Must keep modular-monolith boundaries clean (`Section 2.5`).

**14. Acceptance Criteria**
- `AC-L7-001`: Given a sample custom tool or provider implemented against the Extension SDK contract, when validated and loaded by Craftoria, then it registers in `D1`/`L2` and passes schema checks.

**15. Verification Method**
Integration Test (`AC-L7-001`).

**16. Open Decisions**
- `OPEN DECISION`: Exact ABI/packaging boundary for third-party extensions (out-of-process JSON-RPC/stdio vs. WASM vs. Rust crate compile-time).

---

### M. Additional Agent Capabilities

#### M1 — Self-Learning Skills

**1. Overview**
Capability for an agent to detect repeated task patterns or successful multi-step procedures and propose a draft `SKILL.md` (`C1`) skill for future reuse.

**2. Objective**
Turns recurring user workflows into reusable skills without manual authoring from scratch.

**3. User Stories**
- As a user, I want the agent to suggest saving a repeated workflow as a skill—and require my explicit review and approval before activating it—so that automation improves safely.

**4. Functional Requirements**
- `FR-M1-001`: When a recurring pattern is detected, the agent may generate a candidate `SKILL.md` draft and submit it for `C6` (Skill Validation).
- `FR-M1-002`: Proposed skills shall enter a pending-approval state (`I3`) and remain **inactive** until explicitly approved by the user.
- `FR-M1-003`: Self-Learning Skills shall **never** grant themselves new tools or elevated permissions (`Part I M1`).

**5. Inputs**
Completed task patterns (`K7`, `D11`), existing `skills` registry (`C4`).

**6. Outputs**
Candidate `SKILL.md` draft, `C6` validation report, `I3` approval request, `H8` notification.

**7. Expected Workflow**
1. Agent/analyzer detects repeatable procedure.
2. Drafts `SKILL.md` (`C1`).
3. Runs `C6` validation.
4. Creates `I3` approval request and notifies user (`H8`).
5. Only if approved by user does `C5` activate the skill.

**8. System Components & Interactions**
Skills System (`C1`, `C5`, `C6`), Approval System (`I3`), Notifications (`H8`), Agent Runtime (`A1`).

**9. Data Requirements**
Draft skill metadata + `pending_approval` status in `skills` / `approvals`.

**10. Permissions & Security**
**Mandatory user approval before activation**; zero silent self-escalation of permissions (`Part I M1`).

**11. Error Handling & Edge Cases**
- Draft fails `C6` validation: discard or mark invalid with explanation without prompting activation.

**12. Dependencies**
Hard: `C1`, `C5`, `C6`, `I3`, `H8`.

**13. Constraints & Limitations**
Must not spam users with skill proposals on one-off tasks (`PROPOSED`: configurable threshold/opt-out).

**14. Acceptance Criteria**
- `AC-M1-001`: Given an agent proposing a new skill from a completed workflow, when the draft is created, then it passes `C6` validation and remains disabled in `C4` until the user explicitly approves it via `I3`.
- `AC-M1-002`: Given a proposed skill requesting a tool outside the agent's current permissions, when proposed, then the system does not grant that permission automatically.

**15. Verification Method**
Security Test (`AC-M1-001`, `AC-M1-002`), Integration Test (`AC-M1-001`).

**16. Open Decisions**
- `OPEN DECISION`: Pattern-detection trigger criteria and user opt-in/frequency settings.

---

#### M2 — Goal Management

**1. Overview**
Long-horizon objective tracking allowing users to define high-level goals that agents decompose into linked tasks, milestones, and progress updates.

**2. Objective**
Connects multi-session objectives to concrete backend tasks (`K7`) and proactive `F6` Heartbeat checks.

**3. User Stories**
- As a user, I want to define a multi-day project goal and track all linked tasks and milestones in the Dashboard, so that long-term work stays organized.

**4. Functional Requirements**
- `FR-M2-001`: Users shall be able to create, prioritize, update, pause, and close high-level goals linked to a workspace (`G1`).
- `FR-M2-002`: Goals shall link to child `tasks` (`K7`) and compute progress strictly from real backend task states.

**5. Inputs**
Goal title, description, success criteria, workspace ID, linked task IDs.

**6. Outputs**
Persisted goal records, derived progress status, Dashboard goal views.

**7. Expected Workflow**
1. User creates goal.
2. Agent decomposes goal (`A2`) into linked tasks.
3. As tasks complete (`K7`), goal progress updates automatically.

**8. System Components & Interactions**
Goal Manager, Multi-Step Reasoning (`A2`), Persistent Task State (`K7`), Heartbeat (`F6`), Dashboard (`H1`).

**9. Data Requirements**
Goals entity (goal_id, workspace_id, title, description, status, priority, created_at) + goal-to-task links in SQLite.

**10. Permissions & Security**
Goal progress is strictly separate from World `W21` Quests and `W29` XP.

**11. Error Handling & Edge Cases**
- Linked task fails: surface blocked/attention-needed status on goal rather than marking complete.

**12. Dependencies**
Hard: `K7`, `A2`. Optional: `G1`, `F6`.

**13. Constraints & Limitations**
Must not lock agent tools behind goal completion.

**14. Acceptance Criteria**
- `AC-M2-001`: Given a goal linked to 3 backend tasks, when 2 complete and 1 fails, then the goal reflects 2/3 completed with 1 failed/blocked and does not report 100% completion.

**15. Verification Method**
Integration Test (`AC-M2-001`).

**16. Open Decisions**
- `PROPOSED`: Support optional milestone sub-groups inside a goal.

---

#### M3 — Human-in-the-Loop / Clarify

**1. Overview**
Structured `WAITING_FOR_INPUT` pause state (`Section 4.2`) enabling an agent to ask the user clarifying questions or request missing decisions when ambiguity prevents safe autonomous progress.

**2. Objective**
Avoids wasted tokens and wrong assumptions on underspecified requests.

**3. User Stories**
- As an agent, I want to pause and ask the user a focused question when requirements are ambiguous, so that I proceed accurately once answered.

**4. Functional Requirements**
- `FR-M3-001`: When clarification is needed, the runtime shall transition the task to `WAITING_FOR_INPUT`, persist the question/options payload, and emit `H8` notification.
- `FR-M3-002`: Submitting a user reply via Chat (`H2`), Quick Control, Dashboard, or Channels (`H5`–`H7`) shall append the answer to context (`A4`) and resume `RUNNING`.

**5. Inputs**
Agent clarification question (and optional choices), user response.

**6. Outputs**
`WAITING_FOR_INPUT` state, `H8` notification, resumed `RUNNING` task.

**7. Expected Workflow**
1. Agent invokes clarify/ask-user action.
2. Task transitions to `WAITING_FOR_INPUT` in SQLite (`K7`).
3. User notified (`H8`) and replies in `H2`/`H5`–`H7`.
4. Runtime resumes `A1` loop with user's answer.

**8. System Components & Interactions**
Agent Runtime (`A1`, `E7`), Persistent Task State (`K7`), Notifications (`H8`), Chat (`H2`), Multi-Channel Sessions (`H9`).

**9. Data Requirements**
Pending question payload stored in `tasks` / `task_events`.

**10. Permissions & Security**
Distinct from `I3` Approval System; clarification replies cannot grant `Prohibited` permissions.

**11. Error Handling & Edge Cases**
- Backend restarts while `WAITING_FOR_INPUT`: task remains `WAITING_FOR_INPUT` and resumes cleanly when user answers.

**12. Dependencies**
Hard: `A1`, `K7`, `H8`. Optional: `H2`, `H9`.

**13. Constraints & Limitations**
Must remain non-blocking to other background tasks (`F3`).

**14. Acceptance Criteria**
- `AC-M3-001`: Given a running task that requests user clarification, when it pauses, then `tasks` status is `WAITING_FOR_INPUT`, an `H8` notification is emitted, and providing a reply resumes execution to completion.

**15. Verification Method**
Integration Test (`AC-M3-001`), End-to-End Test (`AC-M3-001`).

**16. Open Decisions**
- `CONFIRMED`: `WAITING_FOR_INPUT` is an official lifecycle state (`Section 4.2`).

---

#### M4 — Session Steering

**1. Overview**
Live runtime controls allowing users to redirect, inject new instructions into, pause (`F9`), or cancel an active task/session without restarting from scratch.

**2. Objective**
Gives users immediate, fine-grained control over running agents (`Section 4.3`).

**3. User Stories**
- As a user, I want to steer or cancel an active agent mid-task when I notice it heading in the wrong direction, so that I save time and compute budget.

**4. Functional Requirements**
- `FR-M4-001`: Users shall be able to send a steering instruction, pause (`F9`), or cancel signal to any `RUNNING`/`PAUSED`/`WAITING_FOR_INPUT` task.
- `FR-M4-002`: Cancellation shall stop further model/tool calls, cascade to child subagents (`E9`), terminate active child processes (`D4`), and mark the task `CANCELLED` (never `COMPLETED`).

**5. Inputs**
Steering message, pause, resume, or cancel command for `task_id`/`session_id`.

**6. Outputs**
Updated task state, cancelled child subagents/processes, `A10` history entry.

**7. Expected Workflow**
1. User sends steering message or clicks Cancel in Quick Control/Chat/Dashboard.
2. Gateway routes signal to active Tokio task handle.
3. Runtime applies steering message at next loop turn or aborts/cleans up immediately on cancel.

**8. System Components & Interactions**
Agent Runtime (`A1`, `E7`), Parent-Child Tracking (`E9`), Process Management (`D4`), Pause & Resume (`F9`), Quick Control (`Section 7.2`).

**9. Data Requirements**
Cancellation/steering events persisted in `task_events` and `messages`.

**10. Permissions & Security**
Authenticated owner/devices only (`I8`, `H10`).

**11. Error Handling & Edge Cases**
- Task already finished when cancel arrives: return idempotent status notice (`already completed`).

**12. Dependencies**
Hard: `A1`, `E7`, `D4`, `E9`, `K7`. Optional: `F9`.

**13. Constraints & Limitations**
Cannot un-send an HTTP request already transmitted to an external provider, but cancels stream consumption immediately.

**14. Acceptance Criteria**
- `AC-M4-001`: Given a `RUNNING` task with an active subagent and child process, when the user triggers Cancel via Session Steering, then the parent task, subagent, and child process all terminate cleanly and status is persisted as `CANCELLED`.

**15. Verification Method**
Integration Test (`AC-M4-001`), End-to-End Test (`Section 10.2` user cancellation).

**16. Open Decisions**
- `CONFIRMED`: User cancellation required (`Section 4.3`, `Section 10.2`).

---

#### M5 — Batch Execution

**1. Overview**
Managed execution of a batch of related inputs/tasks, tracking individual item outcomes alongside overall batch status.

**2. Objective**
Automates repetitive multi-item workloads reliably without manual looping.

**3. User Stories**
- As a user, I want to run an agent prompt across 20 files or inputs as one batch and see which items succeeded or failed, so that partial failures don't waste the entire run.

**4. Functional Requirements**
- `FR-M5-001`: Batch Execution shall create a parent batch record and individual item tasks, executing items with bounded concurrency (`E2`).
- `FR-M5-002`: Failure of one batch item shall not abort remaining independent items unless fail-fast is explicitly configured; aggregate batch status shall accurately report `succeeded`, `failed`, and `pending` counts.

**5. Inputs**
List of input items, shared task/workflow template, concurrency limit, fail-fast flag.

**6. Outputs**
Per-item results/artifacts (`G5`), aggregate batch summary, `K5` cost rollup.

**7. Expected Workflow**
1. User submits batch definition.
2. Backend creates batch + item tasks in SQLite.
3. Dispatches items concurrently within `E2` & `W42` limits.
4. Updates aggregate counts as each item finishes.

**8. System Components & Interactions**
Batch Runner, Parallel Execution (`E2`), Retry Mechanism (`F8`), Persistent Task State (`K7`), Compute Budget (`W42`).

**9. Data Requirements**
Batch record + item task links in SQLite.

**10. Permissions & Security**
Each item executes under the batch's assigned `I1` permission profile and `W42` budget.

**11. Error Handling & Edge Cases**
- `W42` budget exhausted mid-batch: pause remaining pending items cleanly (`PAUSED`) while preserving completed item results.

**12. Dependencies**
Hard: `A1`, `E2`, `K7`. Optional: `F8`, `W42`, `G5`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for max batch size and default concurrency.

**14. Acceptance Criteria**
- `AC-M5-001`: Given a batch of 5 items where item 3 fails permanently, when the batch finishes, then items 1, 2, 4, and 5 still complete and the batch summary reports 4 succeeded and 1 failed.

**15. Verification Method**
Integration Test (`AC-M5-001`).

**16. Open Decisions**
- `OPEN DECISION`: Max items per batch and default item concurrency.

---

#### M6 — Workflow Pipelines

**1. Overview**
User-defined multi-step workflows (`workflows` entity) connecting tasks, agents, tools, conditional branches, and approval gates into repeatable execution pipelines.

**2. Objective**
Enables structured, deterministic multi-stage automation beyond single-prompt execution.

**3. User Stories**
- As a user, I want to chain a research agent, a coding agent, a test step, and an approval gate into a reusable pipeline, so that complex processes run consistently.

**4. Functional Requirements**
- `FR-M6-001`: Users shall be able to define, validate, trigger, pause, and monitor multi-step `workflows` with sequential/parallel steps and conditional transitions.
- `FR-M6-002`: Workflow runs shall persist step-by-step state in SQLite (`K7`) and support triggers from UI, `F1` Cron, `F4` Event Hooks, and `F5` Webhooks.

**5. Inputs**
Workflow definition (steps, edges/conditions, inputs), trigger event.

**6. Outputs**
Persisted `workflows` definition, workflow run state, step outputs/artifacts (`G5`), `W37`/`W39` visual events.

**7. Expected Workflow**
1. User creates/validates workflow (DAG/cycle check).
2. Trigger starts workflow run.
3. Engine executes runnable steps, passes outputs to downstream steps, pauses at `I3` approval steps if configured.
4. Marks run `COMPLETED` or `FAILED`.

**8. System Components & Interactions**
Workflow Engine, Database (`workflows`, `tasks`), Agent Runtime (`A1`), Parallel Execution (`E2`), Automation (`F1`–`F5`), Approval (`I3`), World Event Adapter (`W37`, `W39`).

**9. Data Requirements**
`workflows` (workflow_id, name, definition_json, enabled, version) and workflow run/step records in SQLite.

**10. Permissions & Security**
Each workflow step runs under explicit `I1` permissions; cannot skip `I3` gates.

**11. Error Handling & Edge Cases**
- Cyclic dependency in definition: reject at validation time.
- Step failure: execute configured `on_error` branch or fail workflow cleanly without running dependent downstream steps.

**12. Dependencies**
Hard: `A1`, `K7`, `I1`. Optional: `E2`, `F1`, `F4`, `F5`, `I3`, `L6`.

**13. Constraints & Limitations**
Must be exportable/importable via `L6`.

**14. Acceptance Criteria**
- `AC-M6-001`: Given a 3-step workflow where Step 2 depends on Step 1's output and Step 3 has a conditional branch, when executed, then Step 2 receives Step 1's output and only the matching Step 3 branch executes.

**15. Verification Method**
Integration Test (`AC-M6-001`), Unit Test (cycle/DAG validation).

**16. Open Decisions**
- `OPEN DECISION`: Workflow definition schema format (JSON/YAML DAG) and visual editor scope in MVP Dashboard.

---

#### M7 — Tool Schema Discovery

**1. Overview**
Dynamic runtime inspection and validation of tool input/output JSON schemas and parameter requirements (`D1`, `D7`, `D8`, `L1`).

**2. Objective**
Enables agents and the runtime to understand and validate dynamically registered tools without hardcoded schemas.

**3. User Stories**
- As the Agent Runtime, I want to inspect every registered tool's JSON schema dynamically, so that model tool calls are accurately formatted and validated.

**4. Functional Requirements**
- `FR-M7-001`: Every tool in `D1` (built-in, custom, MCP, plugin) shall expose a valid JSON Schema for its parameters.
- `FR-M7-002`: `A3` (Tool Calling) shall validate incoming arguments against the discovered schema before executing the tool handler.

**5. Inputs**
`tool_id` lookup or dynamic registration payload (`D7`, `D8`, `L1`).

**6. Outputs**
Validated JSON Schema object for `A4` prompt injection and `A3` argument validation.

**7. Expected Workflow**
1. Tool registers in `D1` -> schema validated.
2. `D10` / `A4` fetches permitted tool schemas.
3. `A3` validates model arguments against schema at call time.

**8. System Components & Interactions**
Tool Registry (`D1`), Tool Discovery (`D10`), Tool Calling (`A3`), MCP Integration (`D7`), Extension SDK (`L7`).

**9. Data Requirements**
`schema_json` stored in `tool_registry` (`D1`).

**10. Permissions & Security**
Only exposes schemas for tools permitted by `D9` / `I2`.

**11. Error Handling & Edge Cases**
- Malformed JSON Schema from external MCP server: reject/quarantine that tool without crashing other tools.

**12. Dependencies**
Hard: `D1`. Used by `A3`, `D7`, `D8`, `D10`, `L1`, `L7`.

**13. Constraints & Limitations**
Must adhere to standard JSON Schema subset supported by target LLM adapters (`L2`).

**14. Acceptance Criteria**
- `AC-M7-001`: Given a dynamically registered MCP or custom tool with required integer parameter `limit`, when an agent invokes it with `limit: "abc"`, then schema validation rejects the call before handler execution.

**15. Verification Method**
Unit Test (`AC-M7-001`), Integration Test (`AC-M7-001`).

**16. Open Decisions**
- `PROPOSED`: JSON Schema Draft 2020-12 / Draft-07 compatible subset normalized per `L2` provider adapter.

---

#### M8 — Data Export

**1. Overview**
Structured export of Craftoria operational records—conversations (`A10`), tasks (`K7`), tool logs (`D11`), memories (`B1`), cost reports (`K5`), and audit logs (`I7`)—in documented formats.

**2. Objective**
Prevents user data lock-in and supports external analysis, archiving, and compliance reporting.

**3. User Stories**
- As a user, I want to export my conversation history, task logs, and cost reports as JSON/CSV/Markdown, so that I can archive or analyze them externally.

**4. Functional Requirements**
- `FR-M8-001`: Users shall be able to export selected data categories and date/workspace ranges via Control Dashboard or CLI (`L4`) in documented formats (`JSON`, `CSV`, `Markdown` `PROPOSED`).
- `FR-M8-002`: All exported data shall pass `I4` secret redaction; raw secrets shall never appear in exports.

**5. Inputs**
Export scope (entities, date range, workspace filter), output format.

**6. Outputs**
Downloadable/saved export file + `I7` audit log for security-sensitive exports (`PROPOSED`).

**7. Expected Workflow**
1. User requests export via Dashboard or CLI.
2. Backend queries SQLite within authorized scope, applies `I4` redaction.
3. Streams/writes formatted export file.

**8. System Components & Interactions**
Data Export service, Database, Secret Management (`I4`), Control Dashboard (`H1`), CLI (`L4`).

**9. Data Requirements**
Reads `messages`, `tasks`, `task_events`, `tool_executions`, `memories`, `audit_logs`, usage records.

**10. Permissions & Security**
Authenticated owner only (`I8`, `I9`); `I4` secret redaction mandatory.

**11. Error Handling & Edge Cases**
- Very large export: stream output to file/response rather than buffering unbounded memory.

**12. Dependencies**
Hard: `I4`, `I8`. Optional: `L4`, `H1`.

**13. Constraints & Limitations**
Distinct from `M9` (full system Backup & Restore) and `L6` (portable config Import/Export).

**14. Acceptance Criteria**
- `AC-M8-001`: Given conversation and tool logs containing redacted secrets, when exported via Data Export to JSON, then all records are valid JSON and contain zero plaintext secrets.

**15. Verification Method**
Integration Test (`AC-M8-001`), Security Test (`AC-M8-001`).

**16. Open Decisions**
- `PROPOSED`: Support JSON (all types), CSV (costs/logs), and Markdown (conversations).

---

#### M9 — Backup & Restore

**1. Overview**
Transaction-safe backup and verified restoration covering SQLite database, workspaces, artifacts, configuration, user-managed skills, and metadata (`Section 5.1`, `Section 12.3–12.4`).

**2. Objective**
Ensures full recoverability across hardware failures, migrations, and Docker updates (`Section 10.2`, `Section 12.1`).

**3. User Stories**
- As an operator, I want to create transaction-safe backups and test restoring them via CLI/Dashboard, so that my Craftoria data is safe even during active workloads.

**4. Functional Requirements**
- `FR-M9-001`: Database backup shall use SQLite's online/transaction-safe backup mechanism (never raw file copy of an active WAL DB alone, `Section 5.1`).
- `FR-M9-002`: Backups shall include database, workspaces (`G1`), artifacts (`G5`), config (`L5`), user-managed skills (`C5`), and metadata, while handling secrets (`I4`) separately without plaintext exposure (`Section 12.3`).
- `FR-M9-003`: Restore shall verify archive integrity/checksums and schema version compatibility before replacing live data.

**5. Inputs**
Backup target path/schedule, restore archive path, confirmation.

**6. Outputs**
Verified backup archive + manifest/checksum, or restored instance state.

**7. Expected Workflow**
1. Backup triggered via CLI (`L4`) or Dashboard/Schedule (`F1`).
2. Executes SQLite online backup API to staging dir.
3. Packages workspaces, artifacts, configs, skills (excluding plaintext secrets) with checksum manifest.
4. On restore: verifies checksums, checks migration compatibility, restores atomically, and runs `K8` health check.

**8. System Components & Interactions**
Backup & Restore service, SQLite (`Section 5.1`), Workspace (`G1`), Artifacts (`G5`), Skills (`C5`), Secrets (`I4`), CLI (`L4`).

**9. Data Requirements**
Backup manifest (craftoria_version, schema_version, checksums, timestamp, included_components).

**10. Permissions & Security**
**Secrets must never be stored in plaintext in unencrypted backups** (`Section 12.3`).

**11. Error Handling & Edge Cases**
- Corrupted archive or checksum mismatch on restore: abort before overwriting live database/files.

**12. Dependencies**
Hard: `Section 5.1` SQLite, `I4`, `G1`, `G5`, `C5`, `L5`. Optional: `L4`, `F1`.

**13. Constraints & Limitations**
Must be tested in both Local and Docker Compose volume environments (`Section 10.2`, `Section 12.4`).

**14. Acceptance Criteria**
- `AC-M9-001`: Given an active SQLite WAL database with ongoing writes, when a backup is created and restored into a fresh instance, then SQLite integrity check passes, all tasks/pins/artifacts/skills are intact, and no plaintext secrets exist in the backup archive.
- `AC-M9-002`: Given a tampered/corrupted backup archive, when restore is attempted, then integrity verification fails and live data remains untouched.

**15. Verification Method**
Integration Test (`AC-M9-001`, `AC-M9-002`), Security Test (`AC-M9-001`), End-to-End Test (`Section 12.4` restore testing).

**16. Open Decisions**
- `OPEN DECISION`: Optional encrypted secret-bundle export format vs. re-entering secrets on restore (`Section 12.3`).

---

## 8. World Feature Specifications

### A. World Structure & Environment

#### W1 — Biome

**1. Overview**
Distinct environmental region in the Hybrid Open World (`Section 8.1`) with unique terrain tiles, flora, resources, wildlife, weather profiles, audio ambience, and unlock requirements. Eight biomes are planned: `Meadow`, `Forest`, `Coast`, `Swamp`, `Desert`, `Snowfield`, `Enchanted Forest`, and `Volcanic`.

**2. Objective**
Provides spatial variety, exploration progression, and distinct visual/audio atmospheres without fragmenting the platform or gating agent tools.

**3. User Stories**
- As a user, I want to explore 8 distinct biomes with unique visuals and resources as I progress in the world, while keeping all my AI agent capabilities unlocked from day one.

**4. Functional Requirements**
- `FR-W1-001`: The World Engine shall define biome boundaries on the Overworld (`W6`) matching World Map (`Section 8.6`) coordinates.
- `FR-W1-002`: Adjacent unlocked Overworld biomes shall connect seamlessly without full-screen loading transitions (`Part IV 4.14`).
- `FR-W1-003`: Locked biomes shall block player entry (`Section 10.2`) until unlock conditions (`W30` Level / exploration) are met, while never restricting Agent Domain features (`Section 1.2 #6`).

**5. Inputs**
Player coordinates, `world_state`, `progression` level (`W30`), biome asset bundles (`Section 9.7`).

**6. Outputs**
Active biome HUD indicator (`Section 7.4`), streamed biome asset bundle, biome weather/ambience.

**7. Expected Workflow**
1. Player approaches biome boundary in `W6` Overworld.
2. Engine checks unlock status in `progression` (`W30`).
3. If unlocked, background-loads target biome bundle (`Section 9.7`) and transitions ambience/HUD; if locked, blocks passage with clear unlock requirement message.

**8. System Components & Interactions**
World Simulation, Progression System (`W30`), Presentation Layer (PixiJS, HUD), Asset Loader (`Section 9.7`).

**9. Data Requirements**
Biome definitions, boundary coordinates, and unlock states in `world_state` / `progression`.

**10. Permissions & Security**
Biome unlock state owned by Progression/World backend (`Section 5.3`); client cannot bypass locked biome boundaries.

**11. Error Handling & Edge Cases**
- Biome asset fails to load: render safe fallback tile/placeholder and log warning without crashing (`Section 10.2`).

**12. Dependencies**
Hard: `W6`, `W9`, `W30`, `W35`. Optional: `Section 9.7` Asset Bundles.

**13. Constraints & Limitations**
Never load all 8 biome asset bundles simultaneously (`Section 9.7`). `OPEN DECISION`: Final unlock levels (`Section 8.1`, `Section 15`).

**14. Acceptance Criteria**
- `AC-W1-001`: Given a player at Level 1 attempting to enter a locked higher-level biome, when they reach the biome boundary, then entry is blocked and an unlock requirement notice is shown, while all Agent Domain tools remain fully usable.
- `AC-W1-002`: Given two adjacent unlocked biomes, when the player walks across the boundary, then the HUD biome indicator updates seamlessly without a loading screen.

**15. Verification Method**
Integration Test (`AC-W1-001`), Visual/UI Test (`AC-W1-002`), End-to-End Test (`Section 10.2` locked biome).

**16. Open Decisions**
- `CONFIRMED`: 8 planned biomes (`Section 8.1`).
- `OPEN DECISION`: Final biome unlock level balancing (`Section 8.1`, `Section 15`).

---

#### W2 — Village

**1. Overview**
Small inhabited settlement (`Section 8.2`) featuring friendly NPCs (`W11`), basic facilities, and local resource/quest points.

**2. Objective**
Provides cozy early-world landmarks, NPC interactions, and safe recovery points.

**3. User Stories**
- As a user, I want to visit villages in the world to talk to NPCs, rest, and pick up world quests.

**4. Functional Requirements**
- `FR-W2-001`: Villages shall render seamlessly within `W6` Overworld (or via building interiors) with persistent location pins (`Section 8.6`) once discovered.
- `FR-W2-002`: Villages shall host `W11` NPCs, basic crafting/resting spots, and `W21` quests.

**5. Inputs**
`world_locations` data, player proximity/interaction.

**6. Outputs**
Rendered village structures (`Section 9.3 D`), NPC dialogue/quest prompts, discovered map pin.

**7. Expected Workflow**
1. Player approaches village in `W6`.
2. Engine marks location discovered in `world_locations` and activates local NPCs.
3. Player interacts with NPCs or facilities.

**8. System Components & Interactions**
World Simulation, NPC (`W11`), Quest (`W21`), Crafting (`W18`), Presentation Layer.

**9. Data Requirements**
`world_locations` (location_id, type=`village`, coords, discovered) in SQLite.

**10. Permissions & Security**
World-only state; never alters Agent Domain data.

**11. Error Handling & Edge Cases**
- Missing building sprite: render placeholder without crash (`Section 10.2`).

**12. Dependencies**
Hard: `W6`, `W11`, `W35`. Optional: `W18`, `W21`.

**13. Constraints & Limitations**
Must respect viewport culling and active entity caps (`Section 10.3`).

**14. Acceptance Criteria**
- `AC-W2-001`: Given an undiscovered Village in `world_locations`, when the player enters it, then it is marked discovered on the World Map and persists across restart.

**15. Verification Method**
Integration Test (`AC-W2-001`), Visual/UI Test (`AC-W2-001`).

**16. Open Decisions**
- `PROPOSED`: Number and biome placement of Villages in MVP.

---

#### W3 — Town

**1. Overview**
Larger inhabited settlement (`Section 8.2`) with expanded facilities (general store, blacksmith, guild hall, tavern, town hall per `Section 9.3 D`).

**2. Objective**
Serves as a regional hub for world crafting, equipment upgrades, `W14` Guild access, and progression activities.

**3. User Stories**
- As a user, I want to visit towns for specialized crafting, equipment upgrades, and Guild services.

**4. Functional Requirements**
- `FR-W3-001`: Towns shall host multiple specialized buildings, merchants/blacksmiths (`W11`), and optional `W14` Guild facilities.
- `FR-W3-002`: Town discovery and merchant/facility states shall persist in SQLite.

**5. Inputs**
`world_locations`, player interactions, `W26` Inventory.

**6. Outputs**
Town UI interactions (crafting/trading/quests), discovered map pin.

**7. Expected Workflow**
1. Player enters Town in `W6`.
2. Discovered flag persists; NPCs and services become interactive.
3. Player trades, crafts (`W18`), or visits `W14` Guild.

**8. System Components & Interactions**
World Simulation, NPC (`W11`), Guild (`W14`), Crafting (`W18`), Equipment (`W27`), Inventory (`W26`).

**9. Data Requirements**
`world_locations` (`type = town`) and NPC/shop state in SQLite.

**10. Permissions & Security**
World-only economy/services; never gates agent features.

**11. Error Handling & Edge Cases**
- Insufficient world materials/currency for trade: reject transaction cleanly with feedback.

**12. Dependencies**
Hard: `W6`, `W11`, `W35`. Optional: `W14`, `W18`, `W27`.

**13. Constraints & Limitations**
Keep active NPC/entity count within low-end device budgets (`Section 10.3`).

**14. Acceptance Criteria**
- `AC-W3-001`: Given a Town with a blacksmith/merchant NPC, when the player interacts to craft or trade with valid materials, then `W26` Inventory updates transactionally and persists across restart.

**15. Verification Method**
Integration Test (`AC-W3-001`).

**16. Open Decisions**
- `PROPOSED`: Town count and exact shop/service inventory for MVP.

---

#### W4 — Cave

**1. Overview**
Underground exploration sub-area (`Section 8.1–8.2`) featuring rocks, mineral veins, hidden passages, and underground creatures.

**2. Objective**
Provides dedicated underground environments for `W20` Mining and `W24` Exploration.

**3. User Stories**
- As a user, I want to enter caves from the Overworld to mine ores and discover hidden passages.

**4. Functional Requirements**
- `FR-W4-001`: Entering a cave entrance in `W6` Overworld shall transition the player into a separate Cave sub-area (`Section 8.1`) while saving return Overworld coordinates.
- `FR-W4-002`: Exiting the cave shall return the player to the exact Overworld entrance coordinates.

**5. Inputs**
Cave entrance interaction, `W10` procedural/authored layout, `W20` mining actions.

**6. Outputs**
Loaded Cave sub-area, updated `player_state` location, mined `W28` resources.

**7. Expected Workflow**
1. Player interacts with Cave entrance (`Section 9.3 D`).
2. Engine saves Overworld return coords in `player_state` and loads Cave sub-area.
3. Player mines (`W20`) / explores (`W24`) / fights (`W23`), then exits back to Overworld.

**8. System Components & Interactions**
World Simulation, Overworld (`W6`), Mining (`W20`), Combat (`W23`), Procedural Generation (`W10`).

**9. Data Requirements**
`world_locations` (`type = cave`), `player_state` (area_id, x, y, return_coords).

**10. Permissions & Security**
Sub-area transitions affect only `player_state`, never Agent Runtime.

**11. Error Handling & Edge Cases**
- Restart while inside a Cave: restore player cleanly inside the Cave with valid return coordinates.

**12. Dependencies**
Hard: `W6`, `W16`, `W35`. Optional: `W10`, `W20`, `W23`.

**13. Constraints & Limitations**
Sub-area transition allowed per Hybrid Open World (`Section 8.1`).

**14. Acceptance Criteria**
- `AC-W4-001`: Given a Cave entrance in Overworld, when the player enters, mines an ore node, restarts, and exits, then the player returns to the exact Overworld entrance and retains mined inventory.

**15. Verification Method**
Integration Test (`AC-W4-001`).

**16. Open Decisions**
- `OPEN DECISION`: Procedural vs. fixed layout for Caves (`Section 15`).

---

#### W5 — Dungeon

**1. Overview**
Structured challenge sub-area (`Section 8.1–8.2`) with rooms, obstacles, encounters, and rewards. May also visualize a complex multi-stage agent task (`W39`).

**2. Objective**
Supports optional adventure challenges and provides a rich visual metaphor for complex multi-step agent executions (`W39`).

**3. User Stories**
- As a user, I want to explore Dungeons for loot and optionally view complex multi-stage agent tasks represented as Dungeon progress.

**4. Functional Requirements**
- `FR-W5-001`: Dungeons shall operate as separate sub-areas (`Section 8.1`) with rooms, encounters (`W23`), `W12` Boss rooms, and `W22` Loot.
- `FR-W5-002`: When linked to an agent task (`W39`), Dungeon stage progression shall reflect backend `task_events` without ever determining backend task success or failure (`Section 2.3`).

**5. Inputs**
Dungeon entrance trigger, `W10`/`world_locations` layout, optional `W39` task events.

**6. Outputs**
Dungeon sub-area state, `W22` Loot, `W21` Quest updates.

**7. Expected Workflow**
1. Player enters Dungeon (or views agent-linked Dungeon).
2. Engine loads Dungeon rooms and encounters.
3. Player clears rooms/boss or observes backend-driven stage updates; exits with `W22` Loot.

**8. System Components & Interactions**
World Simulation, Complex Task Execution (`W39`), Boss (`W12`), Combat (`W23`), Loot (`W22`), World Event Adapter.

**9. Data Requirements**
`world_locations` (`type = dungeon`) and dungeon progress state in `world_state`.

**10. Permissions & Security**
**Strict separation:** Losing in a Dungeon never fails or cancels an agent task (`Section 1.2 #7`, `Section 2.3`).

**11. Error Handling & Edge Cases**
- Player defeated in Dungeon: casual recovery at Hub/entrance (`Section 8.4`) without full inventory loss and without touching backend agent tasks.

**12. Dependencies**
Hard: `W6`, `W16`, `W35`. Optional: `W12`, `W22`, `W23`, `W39`.

**13. Constraints & Limitations**
Separate sub-area; must not consume excessive CPU/RAM when inactive.

**14. Acceptance Criteria**
- `AC-W5-001`: Given a Dungeon linked to an active backend agent task (`W39`), when the player character is defeated in Dungeon combat, then the player recovers casually and the backend agent task continues unaffected.

**15. Verification Method**
Integration Test (`AC-W5-001`), End-to-End Test (`AC-W5-001`).

**16. Open Decisions**
- `OPEN DECISION`: Dungeon generation parameters and visual mapping rules for `W39`.

---

#### W6 — Overworld

**1. Overview**
The primary, continuously connected 2D world (`Section 8.1`) linking all 8 biomes, settlements (`W2`, `W3`, `W8`), landmarks, and sub-area entrances.

**2. Objective**
Provides a cohesive, seamless open-world space for exploration and world/agent visualization.

**3. User Stories**
- As a user, I want to walk seamlessly across connected biomes in the Overworld without loading screens between adjacent regions.

**4. Functional Requirements**
- `FR-W6-001`: Main Overworld biomes (`W1`) shall connect seamlessly using chunk/viewport streaming (`Section 10.3`) without loading screens between adjacent main regions (`Part IV 4.14`).
- `FR-W6-002`: Overworld coordinates shall stay 1:1 synchronized with World Map (`Section 8.6`) and `world_entities` positions.

**5. Inputs**
Player movement input, camera viewport bounds, `world_state`, `W10` / map data.

**6. Outputs**
Culled visible tile/entity render scene in PixiJS, updated `player_state` coordinates.

**7. Expected Workflow**
1. Player moves in Overworld.
2. Camera tracks player; renderer culls off-screen objects (`Section 10.3`) and streams adjacent chunks/biome bundles (`Section 9.7`).
3. Coordinates persist periodically and on exit (`player_state`).

**8. System Components & Interactions**
World Simulation, PixiJS Renderer, Biome (`W1`), Procedural Generation (`W10`), World Map (`Section 8.6`).

**9. Data Requirements**
`world_state` and `player_state` (x, y, biome_id) in SQLite.

**10. Permissions & Security**
Single-user local/private world; coordinate updates validated against `W16` collision and `W1` biome locks.

**11. Error Handling & Edge Cases**
- Player stuck out-of-bounds: safe fallback teleport to `W8` Hub.

**12. Dependencies**
Hard: `W1`, `W8`, `W16`, `W35`. Optional: `W10`.

**13. Constraints & Limitations**
Must avoid full-world rendering (`Section 10.3`). `OPEN DECISION`: Final world dimensions/scale (`Section 15`).

**14. Acceptance Criteria**
- `AC-W6-001`: Given a player walking across the Overworld, when objects fall outside the PixiJS camera viewport, then they are culled from active rendering and player coordinates remain consistent with the World Map (`Section 8.6`).

**15. Verification Method**
Performance Test (`AC-W6-001` culling), Integration Test (coordinate consistency).

**16. Open Decisions**
- `OPEN DECISION`: Final Overworld scale and chunk size (`Section 15`).

---

#### W7 — Secret Area

**1. Overview**
Hidden or difficult-to-reach location (`Section 8.1–8.2`) revealed only through active `W24` Exploration.

**2. Objective**
Rewards genuine world exploration with unique discoveries and loot rather than passive level-ups (`Section 8.2`).

**3. User Stories**
- As an explorer, I want rare secret areas to remain hidden until I actually discover them in the world, so that exploration feels rewarding.

**4. Functional Requirements**
- `FR-W7-001`: Secret Areas shall remain hidden from fog of war and map location pins (`Section 8.6`) until the player physically discovers their entrance/trigger (`Section 8.2`).
- `FR-W7-002`: Discovery state shall persist in `world_locations` across restarts.

**5. Inputs**
Player coordinates/interaction at hidden trigger.

**6. Outputs**
Revealed Secret Area sub-area/zone, updated `world_locations` (`discovered = true`), `W22` Loot / `W29` XP.

**7. Expected Workflow**
1. Player explores hidden path/clue in Overworld or Cave.
2. Enters Secret Area trigger -> marks discovered in SQLite.
3. Reveals map pin and grants discovery rewards.

**8. System Components & Interactions**
World Simulation, Exploration (`W24`), World Map (`Section 8.6`), Loot (`W22`).

**9. Data Requirements**
`world_locations` (`type = secret_area`, `discovered`, `coords`).

**10. Permissions & Security**
Secret discovery never gates core agent features.

**11. Error Handling & Edge Cases**
- Duplicate discovery trigger: idempotent reward check (`Section 5.4`, `Section 10.2`) ensures XP/loot granted once.

**12. Dependencies**
Hard: `W6`, `W24`. Optional: `W22`, `W29`.

**13. Constraints & Limitations**
Must not auto-reveal merely because `W30` Level reached a threshold (`Section 8.2`).

**14. Acceptance Criteria**
- `AC-W7-001`: Given an undiscovered Secret Area, when the player levels up without visiting it, then it remains hidden on the map; when the player physically discovers it, it becomes revealed and persists across restart.

**15. Verification Method**
Integration Test (`AC-W7-001`).

**16. Open Decisions**
- `PROPOSED`: Secret Area count and discovery clue types for MVP.

---

#### W8 — Hub

**1. Overview**
The central starting/home location (`Section 8.2`) connecting Craftoria's core visual structures—`W41` Workspaces, `W14` Guild, `W38` Workers, `W40` Artifacts—with exits to the `W6` Overworld.

**2. Objective**
Serves as the intuitive visual anchor where users see their agent operations and launch into world exploration.

**3. User Stories**
- As a user opening Craftoria, I want to land in a clear central Hub where I can see my active agent workers and workspaces, or walk out into the Overworld.

**4. Functional Requirements**
- `FR-W8-001`: Hub shall host visual stations for registered `W41` Workspaces, `W14` Guild/agent hub, and `W38` Workers.
- `FR-W8-002`: Hub shall load and remain navigable even when no AI provider is configured (`Section 1.2 #10`).

**5. Inputs**
`world_locations`, `W41` workspace list, `W38` worker events.

**6. Outputs**
Rendered Hub scene, interactive agent/workspace/artifact shortcuts.

**7. Expected Workflow**
1. User opens Craftoria -> enters World View at Hub (or last saved location).
2. Hub displays active `W38` workers and `W40` artifacts synced from backend.
3. User clicks workers/buildings for text status or walks out to `W6` Overworld.

**8. System Components & Interactions**
World Simulation, Workspace (`W41`), Worker (`W38`), Guild (`W14`), Artifact (`W40`), Quick Control (`Section 7.2`).

**9. Data Requirements**
Hub layout and workspace-slot mappings in `world_state`/`world_locations`.

**10. Permissions & Security**
Hub visuals are read-only projections of backend workspaces/agents; mutations go through `H3` Gateway.

**11. Error Handling & Edge Cases**
- Player character defeated in combat (`W23`): safely recovers at Hub (`PROPOSED`).

**12. Dependencies**
Hard: `W6`, `W35`. Optional: `W14`, `W38`, `W40`, `W41`.

**13. Constraints & Limitations**
Keep Hub clutter-free so agent status remains legible (`Section 7.4`).

**14. Acceptance Criteria**
- `AC-W8-001`: Given a fresh Craftoria launch with no AI provider configured, when World View loads at the Hub, then the player can move, inspect Hub structures, and open Quick Control / Dashboard without errors.

**15. Verification Method**
Visual/UI Test (`AC-W8-001`), End-to-End Test (`AC-W8-001`).

**16. Open Decisions**
- `CONFIRMED`: Hub is one of the 10 location types (`Section 8.2`).

---

#### W9 — Environment

**1. Overview**
Surrounding world simulation conditions (`Section 8.3`) including terrain/props, ambient lighting, **7 agreed weather types** (`Clear`, `Cloudy`, `Rain`, `Thunderstorm`, `Snow`, `Fog`, `Heatwave`), and casual environmental temperature/hazard effects (`Section 8.4`).

**2. Objective**
Creates immersive biome atmosphere and light survival interaction without seasonal complexity or agent interference.

**3. User Stories**
- As a user, I want dynamic regional weather and biome conditions in the world that add cozy atmosphere without ever disrupting my AI agents.

**4. Functional Requirements**
- `FR-W9-001`: Regional weather shall support only the 7 agreed types (`Clear`, `Cloudy`, `Rain`, `Thunderstorm`, `Snow`, `Fog`, `Heatwave`) and **no seasonal cycle** (`Section 8.3`).
- `FR-W9-002`: Environmental hazards (e.g., extreme cold/heat) shall warn the player before gradual `W31` HP impact (`Part IV 4.17`) and be mitigable via `W27` Equipment resistance.

**5. Inputs**
Current `W1` biome, `W25` time of day, weather state machine, `W27` equipment resistance.

**6. Outputs**
Weather VFX (`Section 9.3 K`) / audio (`Section 9.3 L`), temperature/hazard HUD indicators, gradual survival state updates.

**7. Expected Workflow**
1. Environment controller updates regional weather per biome rules.
2. Applies VFX/audio (respecting reduced-animation setting `Section 7.5`).
3. Evaluates player temperature/resistance (`W27`) and issues warnings before gradual HP/stamina effect.

**8. System Components & Interactions**
World Simulation, Biome (`W1`), Day-Night Cycle (`W25`), Equipment (`W27`), HP (`W31`), VFX/Audio (`Section 9.3`).

**9. Data Requirements**
Current weather & temperature state in `world_state` / `player_state`.

**10. Permissions & Security**
Weather/environmental damage never affects Agent Runtime (`Section 1.2 #7`).

**11. Error Handling & Edge Cases**
- Heavy weather VFX on low-end devices or reduced-animation mode: scale down or disable particle VFX cleanly (`Section 7.5`, `Section 10.3`).

**12. Dependencies**
Hard: `W1`, `W25`. Optional: `W27`, `W31`, `W36`.

**13. Constraints & Limitations**
**No seasonal cycle** (`Section 8.3`). Weather VFX must stay within performance budgets (`Section 10.3`).

**14. Acceptance Criteria**
- `AC-W9-001`: Given a player entering a Snowfield or Volcanic biome without cold/heat resistance equipment, when environmental temperature reaches hazard threshold, then a warning displays before gradual `W31` HP loss occurs, and running backend agent tasks remain unaffected.

**15. Verification Method**
Integration Test (`AC-W9-001`), Visual/UI Test (weather VFX + reduced animation toggle).

**16. Open Decisions**
- `CONFIRMED`: 7 weather types; no seasonal cycle (`Section 8.3`).

---

#### W10 — Procedural Generation

**1. Overview**
Algorithmic generation of Overworld terrain details, resource spawns, flora, and eligible sub-area layouts while guaranteeing valid navigation (`W15`), collision (`W16`), and coordinate consistency (`Section 8.3`, `Section 8.6`).

**2. Objective**
Produces rich, varied world content without hand-placing every rock, tree, and cave tile.

**3. User Stories**
- As a user, I want generated world regions and caves to look natural, remain walkable, and stay consistent across restarts.

**4. Functional Requirements**
- `FR-W10-001`: Procedural generation shall produce deterministic results from a stored world seed plus persisted deltas (`PROPOSED`) so terrain and `W6` coordinates remain consistent across reloads.
- `FR-W10-002`: Generated layouts shall validate connectivity/walkability (`W15`, `W16`) so critical entrances and paths are never blocked.

**5. Inputs**
World seed (`world_state`), biome rules (`W1`), authored template constraints (`W2`–`W3`, `W8`).

**6. Outputs**
Generated tile/resource/entity placements integrated into `W6` / `W4` / `W5`.

**7. Expected Workflow**
1. New world initializes seed in `world_state` (or loads existing seed + deltas).
2. Generates chunk/sub-area layout around authored settlements.
3. Validates walkability (`W15`) and registers resource nodes.

**8. System Components & Interactions**
World Simulation, Overworld (`W6`), Biome (`W1`), Pathfinding (`W15`), Hitbox (`W16`), Resource (`W28`).

**9. Data Requirements**
World seed and modified-tile/node deltas in `world_state`.

**10. Permissions & Security**
Generation runs deterministically without blocking Tokio agent workers.

**11. Error Handling & Edge Cases**
- Invalid/blocked generated cave path: regenerate or carve guaranteed path before presenting sub-area.

**12. Dependencies**
Hard: `W1`, `W6`, `W15`, `W16`. Optional: `W4`, `W5`, `W28`.

**13. Constraints & Limitations**
`OPEN DECISION`: Final generation parameters and authored-vs-procedural hybrid strategy (`Section 15`).

**14. Acceptance Criteria**
- `AC-W10-001`: Given a world seed, when a chunk is generated, saved, and reloaded after backend restart, then terrain layout and map coordinates remain identical and walkable.

**15. Verification Method**
Unit Test (determinism & connectivity), Integration Test (`AC-W10-001`).

**16. Open Decisions**
- `OPEN DECISION`: Final world generation parameters and persistence strategy (`Section 15`).

---

### B. Characters & World Entities

#### W11 — NPC

**1. Overview**
Non-player characters (`Section 8.3`, `Section 9.3 E`: villagers, merchants, farmers, blacksmiths, guild NPCs) inhabiting settlements and providing dialogue, shops, services, and `W21` quests.

**2. Objective**
Brings settlements to life and delivers world-side gameplay services.

**3. User Stories**
- As a user, I want to talk to NPCs in Villages and Towns to accept quests, trade items, and learn about the world.

**4. Functional Requirements**
- `FR-W11-001`: NPCs shall have unique entity IDs, roles, positions (`world_entities`), and interactive dialogue/service menus.
- `FR-W11-002`: NPCs shall navigate using `W15` Pathfinding and respect `W16` Hitbox collisions.

**5. Inputs**
`world_entities` state, player interaction trigger, `W25` day-night state (optional schedule).

**6. Outputs**
Dialogue UI, shop/craft/quest interactions (`W21`).

**7. Expected Workflow**
1. Player approaches NPC -> interaction prompt appears (`Section 9.3 J`).
2. Player interacts -> dialogue/service panel opens.
3. Any trade/quest update persists transactionally in SQLite.

**8. System Components & Interactions**
World Simulation, Pathfinding (`W15`), Hitbox (`W16`), Quest (`W21`), Inventory (`W26`), Spritesheet (`W34`).

**9. Data Requirements**
`world_entities` (entity_id, type=`npc`, role, location_id, x, y, state_json) in SQLite.

**10. Permissions & Security**
Distinct from `W13` Subagents / `W38` Workers; ordinary NPCs never execute AI tools unless explicitly representing an agent interface.

**11. Error Handling & Edge Cases**
- Player walks away mid-dialogue: close dialogue cleanly without corrupting state.

**12. Dependencies**
Hard: `W15`, `W16`, `W34`. Optional: `W2`, `W3`, `W21`, `W26`.

**13. Constraints & Limitations**
`OPEN DECISION`: NPC behavior complexity (`Section 15`).

**14. Acceptance Criteria**
- `AC-W11-001`: Given an NPC quest-giver in a Village, when the player interacts with the NPC and accepts a quest, then the quest is persisted in `quests` and appears in the World HUD.

**15. Verification Method**
Integration Test (`AC-W11-001`), Visual/UI Test (dialogue/prompt).

**16. Open Decisions**
- `OPEN DECISION`: NPC behavior/schedule complexity (`Section 15`).

---

#### W12 — Boss

**1. Overview**
Major world encounter (`Section 9.3 H`: Dungeon boss, Regional boss) located in `Boss Arena` (`Section 8.2`) or `W5` Dungeon. May also visually represent a difficult agent task or major milestone.

**2. Objective**
Provides climactic world combat milestones and dramatic visual representation for major agent achievements.

**3. User Stories**
- As a user, I want to challenge regional/dungeon bosses in the world, and optionally see major difficult agent tasks visualized as boss milestones.

**4. Functional Requirements**
- `FR-W12-001`: Bosses shall support multi-phase world combat (`W23`) with dedicated HUD health display and `W22` Loot drops.
- `FR-W12-002`: When visualizing a backend agent milestone/difficult task (`W39`), Boss state shall strictly mirror backend `task_events` and never determine backend task success (`Section 2.3`).

**5. Inputs**
Combat actions (`W23`) or backend `task_events` (when task-linked).

**6. Outputs**
Boss animation/HP updates, `W22` Loot / `W29` XP on world defeat.

**7. Expected Workflow**
1. Player enters Boss Arena / Dungeon boss room (or task-linked milestone triggers).
2. Boss encounter runs (`W23` or `W39` event projection).
3. On defeat, drops `W22` Loot and records completion in `world_state`.

**8. System Components & Interactions**
World Simulation, Dungeon (`W5`), Combat (`W23`), Loot (`W22`), Complex Task Execution (`W39`).

**9. Data Requirements**
Boss entity state and defeat flags in `world_entities` / `world_state`.

**10. Permissions & Security**
Never alters backend `tasks` state (`Section 2.3`).

**11. Error Handling & Edge Cases**
- Player retreats/defeated: reset Boss encounter cleanly without penalizing agent tasks.

**12. Dependencies**
Hard: `W5`, `W16`, `W23`, `W34`. Optional: `W22`, `W39`.

**13. Constraints & Limitations**
Must respect casual survival rules (`Section 8.4`).

**14. Acceptance Criteria**
- `AC-W12-001`: Given a Boss encounter in a Dungeon, when defeated in world combat, then `W22` Loot drops and defeat persists; when linked to an agent milestone, backend task state remains governed solely by Agent Runtime.

**15. Verification Method**
Integration Test (`AC-W12-001`).

**16. Open Decisions**
- `PROPOSED`: Boss respawn vs. one-time defeat rules per Boss Arena.

---

#### W13 — Subagent

**1. Overview**
In-world entity representing an active backend subagent (`E1`) spawned for a delegated sub-task.

**2. Objective**
Visualizes multi-agent delegation and parallel work directly inside World View.

**3. User Stories**
- As a user, I want to see spawned subagents appear in World View working alongside the Main Agent and click them to read their text status, so that multi-agent activity is easy to follow.

**4. Functional Requirements**
- `FR-W13-001`: When `E1` spawns a subagent, the World Event Adapter shall spawn a corresponding `W13` entity linked by `run_id` / `task_id`.
- `FR-W13-002`: Clicking/inspecting a `W13` entity shall display its role (`E4`), text status (`Section 7.5`), and link to Dashboard task details.
- `FR-W13-003`: Despawning or culling `W13` off-screen shall never affect the real backend `subagent_runs` execution.

**5. Inputs**
Backend `subagent.spawned`, `subagent.progress`, `subagent.completed` / `failed` events via `H4` / World Event Adapter.

**6. Outputs**
Animated `W13` sprite (`W34`), movement (`W15`), text status tooltip/panel (`Section 7.5`).

**7. Expected Workflow**
1. Backend `E1` emits `subagent.spawned`.
2. World Event Adapter creates `W13` entity near Main Agent / target `W41` Workspace.
3. Updates animation (`Work`, `Wait`, `Done`) as backend events arrive.
4. Despawns cleanly after completion/dismissal.

**8. System Components & Interactions**
World Event Adapter (`Section 2.4`), Subagent Delegation (`E1`), Pathfinding (`W15`), Spritesheet (`W34`), Presentation Layer (`Section 7.5`).

**9. Data Requirements**
Transient/projected `world_entities` mapping `entity_id` <-> `subagent_run_id`.

**10. Permissions & Security**
Read-only projection; clicking may open Quick Control/Dashboard inspection (`H3` handles any steering/cancellation).

**11. Error Handling & Edge Cases**
- High subagent count (`E2`): cap visible world entities (`Section 10.3`) and group overflow into a counter indicator without dropping backend runs.

**12. Dependencies**
Hard: `E1`, `Section 2.4` World Event Adapter, `W34`. Optional: `W15`, `W41`.

**13. Constraints & Limitations**
Must respect active entity rendering caps (`Section 10.3`).

**14. Acceptance Criteria**
- `AC-W13-001`: Given a backend Main Agent spawning a subagent (`E1`), when the event reaches World View, then a `W13` entity appears with inspectable text status matching `subagent_runs`; closing World View does not stop the backend subagent.

**15. Verification Method**
Integration Test (`AC-W13-001`), End-to-End Test (`AC-W13-001`).

**16. Open Decisions**
- `OPEN DECISION`: Max simultaneous visible `W13` entities before grouping (`Section 10.3`).

---

#### W14 — Guild

**1. Overview**
In-world facility (`Guild hall`, `Guild NPC` per `Section 9.3 D`) representing agent groups, specialized `E4` roles, task boards, and coordinated multi-agent activities.

**2. Objective**
Provides an intuitive world location for browsing agent roles, delegating work, and viewing team-style agent coordination.

**3. User Stories**
- As a user, I want to visit the Guild Hall in World View to see my configured agent roles and active tasks, while still having full access in the Control Dashboard.

**4. Functional Requirements**
- `FR-W14-001`: Interacting with the Guild shall display configured `E5` agents, `E4` roles, and active/available tasks or `W21` quests.
- `FR-W14-002`: Every agent-management action available at the Guild shall also be available directly in Control Dashboard (`Section 7.5`).

**5. Inputs**
Player interaction at Guild building/NPC, backend `E4`/`E5` registry data.

**6. Outputs**
Guild UI panel showing agent roster/roles/quests.

**7. Expected Workflow**
1. Player visits Guild Hall in `W8` Hub or `W3` Town.
2. UI fetches live `agents`/`agent_roles` from `H3`.
3. User inspects roles or dispatches a task via backend gateway.

**8. System Components & Interactions**
World Simulation, Agent Roles (`E4`), Agent Registry (`E5`), Quest (`W21`), Hub (`W8`), Town (`W3`).

**9. Data Requirements**
Reads `agents`, `agent_roles`, `quests`.

**10. Permissions & Security**
All mutations go through `H3` Gateway (`Section 2.3`).

**11. Error Handling & Edge Cases**
- Backend offline/reconnecting: show read-only cached status or connection notice.

**12. Dependencies**
Hard: `E4`, `E5`, `W8` / `W3`. Optional: `W21`.

**13. Constraints & Limitations**
Must never be required to manage agents (`Section 1.2 #5`, `Section 7.5`).

**14. Acceptance Criteria**
- `AC-W14-001`: Given a user visiting the Guild in World View, when they inspect the Guild roster, then it matches the backend `agents`/`agent_roles` registry, and the same management actions work in Control Dashboard without opening World View.

**15. Verification Method**
Integration Test (`AC-W14-001`), Visual/UI Test (`AC-W14-001`).

**16. Open Decisions**
- `PROPOSED`: Guild Hall placement in Hub (`W8`) and major Towns (`W3`).

---

#### W15 — Pathfinding

**1. Overview**
Tile/grid navigation system computing valid obstacle-free paths for NPCs (`W11`), creatures, enemies, `W13` Subagents, and `W38` Workers (`Section 8.3`).

**2. Objective**
Prevents world entities from walking through walls/water or getting stuck on props.

**3. User Stories**
- As a user, I want NPCs and agent workers to walk cleanly around buildings, fences, and rivers instead of clipping or getting stuck.

**4. Functional Requirements**
- `FR-W15-001`: Pathfinding shall compute routes respecting `W16` collision/walkability maps across Overworld chunks and sub-areas.
- `FR-W15-002`: Pathfinding computation shall be bounded per tick/frame so it never degrades rendering or backend agent execution (`Section 10.3`).

**5. Inputs**
Start/target tile coordinates, local walkability grid (`W16`).

**6. Outputs**
Ordered waypoint list or `no_path` status.

**7. Expected Workflow**
1. Entity requests route from A to B.
2. Pathfinding runs bounded search (e.g., A* / flow-field, `PROPOSED`) on local grid.
3. Entity follows waypoints; recalculates if dynamically blocked.

**8. System Components & Interactions**
World Simulation, Hitbox (`W16`), NPC (`W11`), Subagent (`W13`), Worker (`W38`).

**9. Data Requirements**
Walkability layer derived from tileset (`W35`) and static props (`W16`).

**10. Permissions & Security**
CPU-bounded to prevent simulation lag.

**11. Error Handling & Edge Cases**
- Unreachable target (surrounded by obstacles): return `no_path` cleanly and idle/teleport `W13`/`W38` near target without infinite loops.

**12. Dependencies**
Hard: `W16`, `W35`. Used by `W11`, `W13`, `W38`, `W23`.

**13. Constraints & Limitations**
Must stay within frame/CPU budgets (`Section 10.3`).

**14. Acceptance Criteria**
- `AC-W15-001`: Given an obstacle wall between a Worker (`W38`) and a Workspace (`W41`) with an open bridge/door, when Pathfinding computes a route, then the entity navigates through the open path without crossing blocked tiles.

**15. Verification Method**
Unit Test (`AC-W15-001`), Performance Test (pathfinding step budget).

**16. Open Decisions**
- `PROPOSED`: Grid A* with bounded node-expansion budget per tick.

---

#### W16 — Hitbox

**1. Overview**
Collision and interaction bounding geometry (`Section 8.3`) for characters, creatures, buildings, props, projectiles, and interactive triggers.

**2. Objective**
Enforces physical world boundaries, interaction targeting, and combat hit detection.

**3. User Stories**
- As a user, I want solid objects like walls, cliffs, and trees to block movement accurately, and interactive objects to highlight reliably when approached.

**4. Functional Requirements**
- `FR-W16-001`: Hitboxes shall distinguish solid movement colliders, interaction trigger zones, and combat hurtboxes/hitboxes (`W23`).
- `FR-W16-002`: Hitbox dimensions shall align consistently with chosen tile/sprite standards (`Section 9.2`).

**5. Inputs**
Entity/prop positions and collider definitions.

**6. Outputs**
Collision resolution vectors, interaction-in-range events, combat hit events (`W23`).

**7. Expected Workflow**
1. Entity moves or attacks.
2. Collision system checks spatial grid/quadtree against nearby hitboxes.
3. Resolves movement sliding/blocking or emits interaction/hit event.

**8. System Components & Interactions**
World Simulation, Pathfinding (`W15`), Combat (`W23`), Gathering/Mining (`W19`, `W20`), Overworld (`W6`).

**9. Data Requirements**
Collider metadata per tile/building/entity type.

**10. Permissions & Security**
Client-side prediction (if any) must not bypass locked biome/server boundaries (`W1`).

**11. Error Handling & Edge Cases**
- Overlapping spawn: resolve to nearest walkable tile.

**12. Dependencies**
Hard: `W33`, `W35`. Used by `W4`–`W6`, `W11`–`W15`, `W19`–`W20`, `W23`.

**13. Constraints & Limitations**
Spatial partitioning required so collision checks scale cleanly (`Section 10.3`).

**14. Acceptance Criteria**
- `AC-W16-001`: Given a player walking into a solid building wall hitbox, when movement is applied, then the player's position is blocked outside the wall without clipping inside.

**15. Verification Method**
Unit Test (`AC-W16-001`), Integration Test (`AC-W16-001`).

**16. Open Decisions**
- `OPEN DECISION`: Final hitbox dimensions tied to `16×16` vs. `32×32` tile decision (`Section 15`).

---

### C. Gameplay & World Activities

#### W17 — Farming

**1. Overview**
Player farming actions—tilling soil, planting seeds, watering crops, tending growth, and harvesting produce (`Section 8.3`).

**2. Objective**
Delivers cozy Stardew-inspired world gameplay and supplies food/ingredients for crafting and survival.

**3. User Stories**
- As a user, I want to plant seeds, water crops, and harvest food in my Hub/farm area while my agents work in the background.

**4. Functional Requirements**
- `FR-W17-001`: Players shall be able to till eligible soil, plant seeds from `W26` Inventory, water plots, and harvest mature crops using `W27` farming tools.
- `FR-W17-002`: Crop plot states shall persist in SQLite (`world_state`) across restarts.

**5. Inputs**
Player farming tool actions (`Hoe`, `Watering can`, `Seeds`), `W26` Inventory, `W36` growth state.

**6. Outputs**
Updated plot state, harvested items added to `W26` Inventory, `W29` XP, farming animations/VFX.

**7. Expected Workflow**
1. Player equips Hoe -> tills soil plot.
2. Plants seed from `W26` -> waters with Watering Can.
3. `W36` advances growth over time.
4. Player harvests mature crop -> added to `W26` + `W29` XP.

**8. System Components & Interactions**
World Simulation, Farming Simulator (`W36`), Inventory (`W26`), Equipment (`W27`), Progression (`W29`).

**9. Data Requirements**
Farm plot states (plot_id, x, y, soil_state, crop_id, growth_stage, watered, updated_at) in `world_state`.

**10. Permissions & Security**
World-only state; never blocks agent execution.

**11. Error Handling & Edge Cases**
- Planting on un-tilled tile or without seeds: show clear non-blocking feedback.

**12. Dependencies**
Hard: `W26`, `W27`, `W28`, `W36`. Optional: `W29`.

**13. Constraints & Limitations**
Purely optional world activity (`Section 1.2 #6`).

**14. Acceptance Criteria**
- `AC-W17-001`: Given tilled soil and seeds in `W26` Inventory, when the player plants, waters, waits for `W36` maturity, and harvests, then crop items are added to Inventory and persist across restart.

**15. Verification Method**
Integration Test (`AC-W17-001`).

**16. Open Decisions**
- `PROPOSED`: Initial crop set and growth durations for MVP.

---

#### W18 — Crafting

**1. Overview**
Combining collected `W28` materials at crafting stations (`Section 9.3 I`) to produce tools, `W27` equipment, food, potions, and world items (`Section 8.3`).

**2. Objective**
Gives purpose to gathering, mining, and farming while supporting survival and exploration.

**3. User Stories**
- As a user, I want to craft better tools, resistance gear, and healing food from gathered materials.

**4. Functional Requirements**
- `FR-W18-001`: Crafting shall validate recipe availability and required ingredients in `W26` Inventory before executing.
- `FR-W18-002`: Ingredient deduction and crafted item addition shall execute atomically in SQLite.

**5. Inputs**
Selected recipe ID, crafting station context, `W26` Inventory.

**6. Outputs**
Updated `W26` Inventory, crafting animation/VFX, optional `W29` XP.

**7. Expected Workflow**
1. Player opens crafting UI (or interacts with Workbench/Blacksmith).
2. Selects craftable recipe.
3. Backend validates ingredients, deducts inputs, adds output to `W26`.

**8. System Components & Interactions**
World Simulation, Inventory (`W26`), Resource (`W28`), Equipment (`W27`), Progression (`W29`).

**9. Data Requirements**
Recipe definitions (inputs, outputs, station_type) and atomic `inventory` updates.

**10. Permissions & Security**
World-only; atomic transaction prevents item duplication.

**11. Error Handling & Edge Cases**
- Insufficient ingredients or full inventory: abort transaction cleanly and notify player.

**12. Dependencies**
Hard: `W26`, `W28`. Optional: `W27`, `W29`.

**13. Constraints & Limitations**
Crafted world items are distinct from `G5` Agent Artifacts.

**14. Acceptance Criteria**
- `AC-W18-001`: Given sufficient materials in `W26` Inventory for a recipe, when crafted, then ingredients are deducted, the crafted item is added atomically, and inventory persists across restart.

**15. Verification Method**
Unit Test (recipe validation), Integration Test (`AC-W18-001`).

**16. Open Decisions**
- `PROPOSED`: Initial recipe catalog for MVP biomes.

---

#### W19 — Gathering

**1. Overview**
Collecting surface natural resources—wood, branches, fiber, flowers, mushrooms, berries—from Overworld flora and ground nodes (`Section 8.3`, `Section 9.3 B–C`).

**2. Objective**
Supplies baseline materials for crafting and survival from the first minute in `Meadow`.

**3. User Stories**
- As a user, I want to chop trees and gather plants/wood in biomes to collect materials for crafting.

**4. Functional Requirements**
- `FR-W19-001`: Interacting with gatherable nodes (with or without required `W27` tool such as Axe) shall harvest `W28` resources into `W26` Inventory.
- `FR-W19-002`: Depleted nodes shall record respawn state/timers in `world_state`.

**5. Inputs**
Player interact/chop action, equipped `W27` tool, target node (`W16`).

**6. Outputs**
`W28` items added to `W26`, gather/chop animation & particles (`Section 9.3 F, K`), node state update.

**7. Expected Workflow**
1. Player interacts with tree/bush/collectible.
2. Engine verifies tool/range (`W16`), plays animation/audio.
3. Adds yield to `W26` Inventory and marks node depleted until respawn.

**8. System Components & Interactions**
World Simulation, Inventory (`W26`), Resource (`W28`), Equipment (`W27`), Hitbox (`W16`).

**9. Data Requirements**
Resource node state (node_id, depleted_at, respawn_at) in `world_state`.

**10. Permissions & Security**
World-only; never interrupts agent tasks.

**11. Error Handling & Edge Cases**
- Inventory full: leave dropped/uncollected or notify player without losing items (`PROPOSED`).

**12. Dependencies**
Hard: `W16`, `W26`, `W28`. Optional: `W27`, `W29`.

**13. Constraints & Limitations**
Respect casual stamina recovery (`Section 8.4`).

**14. Acceptance Criteria**
- `AC-W19-001`: Given a gatherable resource node in `Meadow`, when gathered, then the expected `W28` resource is added to `W26` Inventory and the node enters depleted/respawn state.

**15. Verification Method**
Integration Test (`AC-W19-001`).

**16. Open Decisions**
- `PROPOSED`: Node respawn intervals per resource type.

---

#### W20 — Mining

**1. Overview**
Extracting stone, coal, iron, copper, gold, rare minerals, and crystals from rocks and ore veins in `W4` Caves, Mines, and rocky terrain (`Section 8.3`, `Section 9.3 C`).

**2. Objective**
Supplies higher-tier mineral resources for equipment upgrades and crafting.

**3. User Stories**
- As a user, I want to mine rocks and ore veins in caves and mines using my pickaxe to obtain metals and crystals.

**4. Functional Requirements**
- `FR-W20-001`: Mining nodes shall check required `W27` pickaxe tier, apply mining hits/stamina, and drop `W28` ores/stone into `W26` Inventory.
- `FR-W20-002`: Depleted ore nodes shall persist state and respawn per world rules.

**5. Inputs**
Pickaxe action, `W27` equipped tool tier, target ore/rock node.

**6. Outputs**
Mined ores/stone in `W26`, mining VFX/audio (`Section 9.3 K, L`), `W29` XP.

**7. Expected Workflow**
1. Player strikes rock/ore node with pickaxe.
2. System checks pickaxe tier compatibility.
3. Reduces node durability -> on break, grants `W28` ores to `W26` and `W29` XP.

**8. System Components & Interactions**
World Simulation, Cave (`W4`), Equipment (`W27`), Inventory (`W26`), Resource (`W28`).

**9. Data Requirements**
Ore node state in `world_state` and `inventory` updates.

**10. Permissions & Security**
World-only activity.

**11. Error Handling & Edge Cases**
- Pickaxe tier too low for rare crystal/ore: show clear *"Higher-tier pickaxe required"* message without breaking node.

**12. Dependencies**
Hard: `W16`, `W26`, `W27`, `W28`. Optional: `W4`, `W29`.

**13. Constraints & Limitations**
Must not consume AI compute/tokens.

**14. Acceptance Criteria**
- `AC-W20-001`: Given an iron ore node requiring a Tier 2 pickaxe, when mined with a Tier 1 pickaxe, it rejects with a tier message; when mined with a Tier 2 pickaxe, it yields iron ore into `W26`.

**15. Verification Method**
Integration Test (`AC-W20-001`).

**16. Open Decisions**
- `PROPOSED`: Pickaxe tier-to-ore mapping table.

---

#### W21 — Quest

**1. Overview**
Objective-based activity (`quests` entity) with requirements, progress tracking, map markers (`Section 8.6`), and rewards (`W29` XP, `W22` Loot, unlocks). Supports both **World Quests** and **Agent-Linked Quests** while keeping them clearly distinguishable.

**2. Objective**
Gives structured direction to world exploration and optionally turns real agent tasks into trackable quests.

**3. User Stories**
- As a user, I want to track world quests and agent-linked quests in the HUD and Map, with clear labels distinguishing game quests from real AI tasks.

**4. Functional Requirements**
- `FR-W21-001`: Quests shall persist in `quests` in SQLite with `quest_type` (`world` vs. `agent_linked`), objectives, status, and rewards.
- `FR-W21-002`: `agent_linked` quests shall update strictly from backend `task_events` (`Section 2.4`), and reward grants shall be **idempotent** (`Section 5.4`, `Section 10.2`) so duplicate events never award double XP/loot.
- `FR-W21-003`: UI shall visually distinguish `world` quests from `agent_linked` tasks (`Part II C W21`).

**5. Inputs**
NPC quest acceptance, world activity triggers, or backend `task_events` (via World Event Adapter).

**6. Outputs**
Persisted `quests` state, HUD active quest tracker (`Section 7.4`), map quest markers (`Section 8.6`), idempotent rewards.

**7. Expected Workflow**
1. Quest accepted or created from backend task mapping.
2. Progress updates on matching world actions or backend `task_events`.
3. On completion, records `reward_claimed` with `event_id` deduplication (`Section 5.4`) and grants `W29` XP / `W22` Loot.

**8. System Components & Interactions**
Progression System, World Simulation, World Event Adapter, World Map (`Section 8.6`), HUD (`Section 7.4`).

**9. Data Requirements**
`quests` (quest_id, quest_type, linked_task_id, status, objectives_json, reward_claimed_event_id); owned by Progression/World.

**10. Permissions & Security**
Idempotency check prevents reward replay (`Section 6.3`, `Section 10.2`); quests never gate core agent tools.

**11. Error Handling & Edge Cases**
- Duplicate `task.completed` event delivered: deduplicate by `event_id` so reward is granted at most once (`Section 10.2`).

**12. Dependencies**
Hard: `W29`, `Section 5.4` Event Model. Optional: `W11`, `W22`, `K7`.

**13. Constraints & Limitations**
Must never blur whether an objective is a world quest or a real AI task.

**14. Acceptance Criteria**
- `AC-W21-001`: Given a completed agent-linked quest whose completion event is delivered twice (`Section 10.2`), when processed by Progression, then `W29` XP and `W22` rewards are granted exactly once.
- `AC-W21-002`: Given active World Quests and Agent-Linked Quests, when viewed in HUD/Quest log, then each clearly indicates its type (`world` vs. `agent_linked`).

**15. Verification Method**
Integration Test (`AC-W21-001`), Visual/UI Test (`AC-W21-002`).

**16. Open Decisions**
- `CONFIRMED`: Progression reward idempotency required (`Section 5.4`, `Section 10.2`).

---

#### W22 — Loot

**1. Overview**
Items, materials, equipment, or rewards dropped from defeated monsters/bosses, chests, or quests. When linked to agent tasks, Loot can visually represent delivered `G5`/`W40` artifacts.

**2. Objective**
Rewards exploration/combat and provides a gratifying visual pickup for task outputs.

**3. User Stories**
- As a user, I want defeated enemies/chests to drop world loot, and completed agent tasks to optionally present deliverables as collectible rewards without locking access in the Dashboard.

**4. Functional Requirements**
- `FR-W22-001`: World loot drops shall add items to `W26` Inventory on pickup and persist state.
- `FR-W22-002`: Task-linked loot shall reference real `artifact_id` (`G5`) so collecting it opens/links the real deliverable, while the file remains downloadable in Control Dashboard regardless.

**5. Inputs**
Combat defeat (`W23`), quest completion (`W21`), or `Task Completion` artifact event (`Section 2.4`).

**6. Outputs**
World loot entity, `W26` Inventory addition or `G5`/`W40` artifact link.

**7. Expected Workflow**
1. Trigger spawns loot drop/chest in world.
2. Player interacts/picks up.
3. World items -> `W26`; artifact-linked loot -> opens/highlights `W40` / `G5` deliverable.

**8. System Components & Interactions**
World Simulation, Inventory (`W26`), Combat (`W23`), Quest (`W21`), Artifact (`W40`, `G5`).

**9. Data Requirements**
World loot table / drop records; `artifact_id` link for task outputs.

**10. Permissions & Security**
Loot never duplicates real `G5` files unnecessarily or blocks Dashboard download.

**11. Error Handling & Edge Cases**
- Inventory full when picking up world loot: keep loot on ground with notice.

**12. Dependencies**
Hard: `W26`. Optional: `W21`, `W23`, `W40`, `G5`.

**13. Constraints & Limitations**
Never gate access to real agent deliverables (`G5`) behind picking up in-world loot.

**14. Acceptance Criteria**
- `AC-W22-001`: Given a task-linked loot chest spawned from a completed agent task, when clicked in World View, then it links to the real `G5` artifact, and that artifact is also accessible in Control Dashboard without opening World View.

**15. Verification Method**
Integration Test (`AC-W22-001`).

**16. Open Decisions**
- `PROPOSED`: Loot despawn/persistence duration for uncollected ground drops.

---

#### W23 — Combat

**1. Overview**
Optional top-down 2D real-time combat (`Section 8.3`) against monsters and bosses (`Section 9.3 H`) using `W27` weapons/shields and `W32` abilities.

**2. Objective**
Provides adventure gameplay in dangerous biomes, caves, and dungeons under casual, non-blocking rules (`Section 8.4`).

**3. User Stories**
- As a user, I want casual 2D combat against biome monsters and dungeon bosses where losing never deletes my inventory or interrupts my running AI agents.

**4. Functional Requirements**
- `FR-W23-001`: Combat shall evaluate player/enemy `W16` hitboxes, weapon/shield stats (`W27`), `W31` HP, and status effects (`Section 8.4`).
- `FR-W23-002`: Defeat at 0 HP shall follow casual rules: **no permanent death, no full inventory loss**, and safe recovery at Hub/checkpoint (`Section 8.4`).
- `FR-W23-003`: Combat outcomes shall **never** affect backend AI agent tasks (`Section 1.2 #7`).

**5. Inputs**
Player attack/block/cast inputs, equipped `W27` gear, enemy AI state, `W16` hitboxes.

**6. Outputs**
Damage/heal events, combat VFX/audio (`Section 9.3 K, L`), `W31` HP changes, `W22` Loot on victory.

**7. Expected Workflow**
1. Player engages monster/boss.
2. Hitbox overlap applies damage/knockback/status effects.
3. On enemy 0 HP: death animation, `W22` Loot + `W29` XP.
4. On player 0 HP: casual recovery at Hub/entrance keeping inventory intact.

**8. System Components & Interactions**
World Simulation, Hitbox (`W16`), Equipment (`W27`), HP (`W31`), Mana (`W32`), Loot (`W22`).

**9. Data Requirements**
`player_state` HP/status effects and enemy `world_entities` state.

**10. Permissions & Security**
Strictly isolated from Agent Domain (`Section 1.2 #7`).

**11. Error Handling & Edge Cases**
- Player defeated during active background agent task: player recovers in Hub while agent task continues running in Tokio.

**12. Dependencies**
Hard: `W16`, `W27`, `W31`. Optional: `W12`, `W22`, `W32`.

**13. Constraints & Limitations**
Casual difficulty only (`Section 8.4`).

**14. Acceptance Criteria**
- `AC-W23-001`: Given a player in combat while an AI agent task is `RUNNING` in the backend, when the player's `W31` HP reaches 0, then the player recovers at the Hub without permanent death or full inventory loss, and the backend agent task continues running uninterrupted.

**15. Verification Method**
Integration Test (`AC-W23-001`), End-to-End Test (`AC-W23-001`).

**16. Open Decisions**
- `CONFIRMED`: Casual difficulty; no permadeath; no full inventory loss (`Section 8.4`).

---

#### W24 — Exploration

**1. Overview**
Discovering new biomes, locations (`W2`–`W7`), and landmarks, clearing fog of war on the World Map (`Section 8.6`), and placing persistent custom map pins.

**2. Objective**
Rewards roaming the Hybrid Open World and gives users persistent spatial bookmarking (`Section 8.6`, `Section 10.2`).

**3. User Stories**
- As a user, I want the World Map fog of war to clear as I explore and my custom map pins (with categories and notes) to remain saved across restarts.

**4. Functional Requirements**
- `FR-W24-001`: Moving through `W6` Overworld and sub-areas shall reveal fog of war and unlock discovered `world_locations` pins (`Section 8.6`).
- `FR-W24-002`: Users shall be able to create, categorize, annotate, edit, and delete `custom_map_pins` persisted in SQLite (`Section 8.6`, `Section 10.2`).

**5. Inputs**
Player coordinates, map zoom/pan, custom pin CRUD requests (coords, category, notes).

**6. Outputs**
Updated fog-of-war state, persisted `custom_map_pins` rows, rendered World Map (`Section 8.6`).

**7. Expected Workflow**
1. Player moves -> clears fog of war around radius and records discovered locations.
2. User opens World Map -> zooms/pans, inspects biome boundaries/legend, or places a custom pin with category & note.
3. Pin saved immediately to SQLite `custom_map_pins`.

**8. System Components & Interactions**
World Simulation, World Map (`Section 8.6`), Database (`custom_map_pins`, `world_locations`), Secret Area (`W7`).

**9. Data Requirements**
`custom_map_pins` (pin_id, area_id, x, y, category, label, notes, created_at) and fog-of-war discovery state in SQLite.

**10. Permissions & Security**
Single-user local/private persistence.

**11. Error Handling & Edge Cases**
- Pin placed outside valid map bounds: clamp or reject with validation message.

**12. Dependencies**
Hard: `W6`, `Section 8.6` World Map. Optional: `W7`, `W29`.

**13. Constraints & Limitations**
World Map coordinates must remain 1:1 consistent with World Simulation (`Section 8.6`).

**14. Acceptance Criteria**
- `AC-W24-001`: Given a user creating a custom map pin with a category and note, when the backend and browser restart, then the custom pin and cleared fog-of-war state remain persisted (`Section 10.2`).

**15. Verification Method**
Integration Test (`AC-W24-001`), End-to-End Test (`Section 10.2` custom pins).

**16. Open Decisions**
- `CONFIRMED`: Custom pins with categories and notes must persist (`Section 8.6`, `Section 10.2`).

---

### D. Simulation & Player Systems

#### W25 — Day-Night Cycle

**1. Overview**
Continuous progression of world time across day, dusk, night, and dawn (`Section 8.3`), affecting ambient lighting, atmosphere, and optional NPC/creature behaviors.

**2. Objective**
Brings a cozy, living passage of time to the 2D world without affecting backend agent schedules.

**3. User Stories**
- As a user, I want the 2D world to cycle naturally between day and night while my scheduled cron jobs (`F1`) run on real wall-clock time.

**4. Functional Requirements**
- `FR-W25-001`: World time shall advance smoothly through day/dusk/night/dawn phases and persist in `world_state`.
- `FR-W25-002`: Day-night lighting shaders/overlays shall respect reduced-animation/performance settings (`Section 7.5`, `Section 10.3`) and never alter real-time `F1`–`F6` agent scheduling.

**5. Inputs**
Elapsed simulation ticks, `world_state` time-of-day.

**6. Outputs**
Updated world time, PixiJS ambient tint/lighting state, optional time-of-day entity state changes.

**7. Expected Workflow**
1. Simulation clock advances world time-of-day.
2. PixiJS updates ambient lighting smoothly.
3. Persists periodic time checkpoints in `world_state`.

**8. System Components & Interactions**
World Simulation, Environment (`W9`), Farming Simulator (`W36`), NPC (`W11`), Presentation Layer.

**9. Data Requirements**
`world_time` / `day_count` in `world_state` (`Section 5.2`).

**10. Permissions & Security**
Strictly visual/world-simulation; decoupled from real wall-clock `F1` cron jobs.

**11. Error Handling & Edge Cases**
- Long offline period: cap/handle elapsed world-time delta cleanly on reload (`PROPOSED`).

**12. Dependencies**
Hard: `W9`. Optional: `W11`, `W36`.

**13. Constraints & Limitations**
Must not introduce seasonal cycles (`Section 8.3`).

**14. Acceptance Criteria**
- `AC-W25-001`: Given a running Craftoria instance, when world time progresses from day to night, then `world_state` updates and PixiJS lighting reflects night phase while wall-clock `F1` cron jobs remain unaffected.

**15. Verification Method**
Integration Test (`AC-W25-001`), Visual/UI Test (`AC-W25-001`).

**16. Open Decisions**
- `OPEN DECISION`: Real-time minutes per in-world day (`PROPOSED`: configurable casual pacing).

---

#### W26 — Inventory

**1. Overview**
Persistent player item storage (`inventory` entity, `Section 5.2`) managing collected resources, seeds, food, potions, tools, equipment, and quest items (`Section 9.3 I`).

**2. Objective**
Provides reliable, persistent item management for all world activities (`W17`–`W23`, `W27`).

**3. User Stories**
- As a user, I want my gathered materials, tools, and crafted items stored persistently in an organized inventory accessible from the HUD.

**4. Functional Requirements**
- `FR-W26-001`: Inventory shall persist item IDs, quantities, categories, and slot/equip metadata in SQLite (`inventory`).
- `FR-W26-002`: Item additions, deductions, stacking, and sorting/moving shall execute transactionally.
- `FR-W26-003`: Casual survival rules apply: player defeat shall never wipe the entire inventory (`Section 8.4`).

**5. Inputs**
Item pickup/harvest/craft/consume/equip actions, HUD shortcut (`Section 7.4`).

**6. Outputs**
Updated `inventory` rows in SQLite, refreshed Inventory UI panel.

**7. Expected Workflow**
1. World activity adds/consumes items.
2. Backend executes transactional SQLite update on `inventory`.
3. UI updates slot display.

**8. System Components & Interactions**
World Simulation, Database (`inventory`), Gathering/Mining/Farming/Crafting (`W17`–`W20`), Equipment (`W27`), Loot (`W22`).

**9. Data Requirements**
`inventory` (slot_id, item_id, quantity, category, metadata_json); owned by World Domain.

**10. Permissions & Security**
Distinct from `G5` Artifact Storage (`Section 5.3`).

**11. Error Handling & Edge Cases**
- Inventory capacity reached: reject excess pickup cleanly without losing existing items.

**12. Dependencies**
Hard: `Section 5.1` SQLite, `W28`. Optional: `W17`–`W20`, `W22`, `W27`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for default inventory slot capacity and max stack size.

**14. Acceptance Criteria**
- `AC-W26-001`: Given items added via `W19` Gathering and `W18` Crafting, when the backend restarts, then all item quantities and categories persist accurately in `inventory`.

**15. Verification Method**
Integration Test (`AC-W26-001`).

**16. Open Decisions**
- `OPEN DECISION`: Default inventory slot count and stack limits (`PROPOSED`: 30–40 slots, 99/999 stack).

---

#### W27 — Equipment

**1. Overview**
Equippable world gear (`Section 9.3 I`: pickaxe, axe, hoe, watering can, fishing rod, sword, shield, armor, helmet, boots, accessories) providing utility tiers, combat stats, and environmental resistance (`Section 8.4`).

**2. Objective**
Enables specialized world interactions and survival mitigation in harsh biomes (`Snowfield`, `Volcanic`).

**3. User Stories**
- As a user, I want to equip tools and protective armor so I can mine harder ores, fight monsters, and resist extreme biome temperatures.

**4. Functional Requirements**
- `FR-W27-001`: Players shall be able to equip and unequip eligible items from `W26` Inventory into designated equipment/tool slots persisted in `player_state`.
- `FR-W27-002`: Equipped gear shall apply tool tier checks (`W20`), combat stats (`W23`), and environmental/temperature resistance (`W9`, `Section 8.4`).

**5. Inputs**
Equip/unequip actions from `W26` Inventory UI.

**6. Outputs**
Updated `player_state` equipped slots, active stat/resistance modifiers, visual tool/gear state.

**7. Expected Workflow**
1. Player equips item from `W26`.
2. Backend validates item category vs. slot and updates `player_state` + `inventory`.
3. World systems (`W9`, `W20`, `W23`) read active modifiers.

**8. System Components & Interactions**
World Simulation, Inventory (`W26`), Mining (`W20`), Combat (`W23`), Environment (`W9`).

**9. Data Requirements**
Equipped slot references in `player_state` (`Section 5.2`).

**10. Permissions & Security**
World-only modifiers; never affect agent tools or permissions.

**11. Error Handling & Edge Cases**
- Equipping wrong category (e.g., food into helmet slot): reject with clear UI feedback.

**12. Dependencies**
Hard: `W26`. Optional: `W9`, `W20`, `W23`.

**13. Constraints & Limitations**
Must survive restarts cleanly.

**14. Acceptance Criteria**
- `AC-W27-001`: Given cold-resistance armor equipped in `player_state`, when entering `Snowfield` (`W1`), then environmental cold damage (`W9`) is reduced/mitigated compared to unequipped state.

**15. Verification Method**
Integration Test (`AC-W27-001`).

**16. Open Decisions**
- `PROPOSED`: Equipment slot list and initial tier progression.

---

#### W28 — Resource

**1. Overview**
Collectible and consumable world materials (`Section 9.3 C, I`: wood, stone, ores, coal, iron, copper, gold, rare minerals, crystals, fiber, food, seeds, potions).

**2. Objective**
Provides the material items circulating through `W17`–`W20` and `W26`.

**3. User Stories**
- As a user, I want distinct world resources across biomes so that exploring new regions yields useful new materials.

**4. Functional Requirements**
- `FR-W28-001`: Every resource type shall define unique `item_id`, category, stack limit, icon (`W33`), and biome spawn/source rules.
- `FR-W28-002`: World resources shall remain strictly separate from AI tokens and `W42` Compute Budget.

**5. Inputs**
Resource catalog definitions, gather/mine/farm yields.

**6. Outputs**
Resource items in `W26` Inventory and world spawn tables.

**7. Expected Workflow**
1. Resource catalog loaded at startup.
2. Spawned in biomes (`W1`, `W10`) or harvested (`W17`, `W19`, `W20`).
3. Consumed by `W18` Crafting or survival recovery (`W31`).

**8. System Components & Interactions**
World Simulation, Inventory (`W26`), Crafting (`W18`), Gathering (`W19`), Mining (`W20`), Farming (`W17`).

**9. Data Requirements**
Static/configurable resource definitions + quantities in `inventory`.

**10. Permissions & Security**
World-only items; no overlap with `I4` or `K5`.

**11. Error Handling & Edge Cases**
- Unknown `item_id` in legacy save: log warning and handle safely without crashing inventory load.

**12. Dependencies**
Hard: `W26`, `W33`.

**13. Constraints & Limitations**
Icons must pass `Section 9.5–9.6` asset validation.

**14. Acceptance Criteria**
- `AC-W28-001`: Given a defined resource item (e.g., Copper Ore), when harvested via `W20` and consumed in `W18`, then `W26` Inventory reflects exact +gain and -cost amounts.

**15. Verification Method**
Unit Test (`AC-W28-001`), Integration Test (`AC-W28-001`).

**16. Open Decisions**
- `PROPOSED`: Complete biome-by-biome resource distribution table.

---

#### W29 — XP

**1. Overview**
Player experience points (`progression` entity) earned from world activities, quests (`W21`), exploration (`W24`), and optional progression rewards on task completion (`Section 2.4`, `Section 8.5`).

**2. Objective**
Drives `W30` player Level progression and optional world unlocks while keeping agent capabilities independent.

**3. User Stories**
- As a user, I want to earn world XP from quests, exploration, and optional agent-completion rewards, without ever receiving duplicate XP for the same event.

**4. Functional Requirements**
- `FR-W29-001`: Progression Domain (`Section 5.3`) shall own `progression` XP and compute level-ups (`W30`) transactionally in SQLite.
- `FR-W29-002`: XP awards triggered by backend events (`Section 2.4`) shall be **strictly idempotent** by `event_id` (`Section 5.4`, `Section 10.2`).
- `FR-W29-003`: Player XP shall remain strictly separate from agent execution progress and `K5` token usage.

**5. Inputs**
Eligible world activity completions, `W21` quest completions, optional `Task Completion` events (`Section 2.4`).

**6. Outputs**
Updated `progression` XP in SQLite, HUD XP bar (`Section 9.3 J`), level-up VFX (`Section 9.3 K`) when threshold crossed.

**7. Expected Workflow**
1. Eligible event arrives with unique `event_id`.
2. Progression checks idempotency ledger (`processed_events` / `reward_claimed_event_id`).
3. If new, adds XP transactionally and checks `W30` level-up.

**8. System Components & Interactions**
Progression Domain (`Section 5.3`), Database (`progression`), Level (`W30`), Quest (`W21`), Event System (`Section 5.4`).

**9. Data Requirements**
`progression` (player_xp, level, processed_event_ids) in SQLite; owned by Progression Domain.

**10. Permissions & Security**
Idempotent against event replay (`Section 6.3`, `Section 10.2`).

**11. Error Handling & Edge Cases**
- Duplicate event received on restart/reconnect: ignore duplicate and return idempotent no-op (`Section 10.2`).

**12. Dependencies**
Hard: `W30`, `Section 5.4` Event Model. Optional: `W21`, `W24`.

**13. Constraints & Limitations**
`OPEN DECISION — Target value requires confirmation.` for XP curve formula.

**14. Acceptance Criteria**
- `AC-W29-001`: Given a `task.completed` event with `event_id = E1` granting an optional XP reward, when `E1` is delivered twice, then Player XP increases only once (`Section 10.2`).

**15. Verification Method**
Integration Test (`AC-W29-001`), Unit Test (level-up calculation).

**16. Open Decisions**
- `OPEN DECISION`: Final XP curve and per-activity XP values.

---

#### W30 — Level

**1. Overview**
Player progression rank derived from `W29` XP, unlocking optional world rewards: biomes (`W1`, proposed Lv 1–15), cosmetics, locations, world skills, and optional world features (`Section 8.1`, `Section 8.5`).

**2. Objective**
Provides clear world milestones while upholding `Section 1.2 #6` (*Progression never locks core agent capabilities*).

**3. User Stories**
- As a user, I want leveling up in the world to unlock new biomes, cosmetics, and world skills, while all AI agent features remain unlocked at Level 1.

**4. Functional Requirements**
- `FR-W30-001`: Reaching level thresholds shall unlock eligible `W1` biomes, cosmetics, world skills, and achievements (`Section 8.5`).
- `FR-W30-002`: Level checks shall **never** gate any Agent Domain feature (`A1`–`M9`, `Section 1.2 #6`, `Section 14 #4`).

**5. Inputs**
`W29` XP total, level threshold table.

**6. Outputs**
Updated `level` in `progression`, unlocked world flags, HUD level indicator & level-up VFX (`Section 9.3 J, K`).

**7. Expected Workflow**
1. `W29` adds XP.
2. Progression evaluates `xp >= next_level_threshold`.
3. Increments `level`, grants world unlocks, emits level-up UI/VFX.

**8. System Components & Interactions**
Progression Domain, XP (`W29`), Biome (`W1`), Achievements (`Section 5.2`), HUD (`Section 7.4`).

**9. Data Requirements**
`progression` (`level`, `unlocked_biomes`, `unlocked_cosmetics`, `world_skills`) in SQLite.

**10. Permissions & Security**
Cannot lock Agent Domain APIs or tools (`Section 14 #4`).

**11. Error Handling & Edge Cases**
- Large single XP award crossing multiple levels: process multi-level jump cleanly and grant all intermediate unlocks.

**12. Dependencies**
Hard: `W29`. Used by `W1` (Biome unlocks).

**13. Constraints & Limitations**
`OPEN DECISION`: Final biome level balancing (`Section 8.1`, `Section 15`).

**14. Acceptance Criteria**
- `AC-W30-001`: Given a Level 1 player, when they access all Agent Domain features (tool calling, subagents, workflows, MCP, Control Dashboard), then zero agent features are blocked by player Level; meanwhile, a Lv 15 biome remains locked until Level 15.

**15. Verification Method**
Integration Test (`AC-W30-001`).

**16. Open Decisions**
- `OPEN DECISION`: Final biome unlock level thresholds (`Section 8.1`, `Section 15`).

---

#### W31 — HP

**1. Overview**
Player character health within Craftoria's casual survival system (`Section 8.4`), alongside Stamina, Temperature, Hunger, and Thirst.

**2. Objective**
Provides light, accessible survival feedback during exploration and combat without punishing or interrupting agent work.

**3. User Stories**
- As a user, I want casual survival mechanics where low HP or hunger warns me gently and recovers easily without permadeath or interrupting my AI agents.

**4. Functional Requirements**
- `FR-W31-001`: `player_state` shall track HP (plus Stamina, Temperature, Hunger, Thirst) and persist values across restarts.
- `FR-W31-002`: Warnings shall appear before critical HP/survival thresholds, damage shall be gradual (`Part IV 4.17`), and reaching 0 HP shall trigger casual recovery (no permadeath, no full inventory loss, `Section 8.4`).
- `FR-W31-003`: Low HP or 0 HP shall **never** affect backend AI agent execution (`Section 1.2 #7`, `Section 14 #6`).

**5. Inputs**
Combat hits (`W23`), environmental hazards (`W9`), hunger/thirst decay, food/potion consumption (`W26`).

**6. Outputs**
Updated `player_state` HP/survival meters, HUD indicators (`Section 9.3 J`), casual recovery transition on 0 HP.

**7. Expected Workflow**
1. Survival/combat event modifies HP.
2. Warning indicator displays when HP/survival drops below warning threshold.
3. Player eats/drinks/heals to recover, or at 0 HP respawns safely at Hub keeping inventory and active agent tasks intact.

**8. System Components & Interactions**
World Simulation, Combat (`W23`), Environment (`W9`), Inventory (`W26`), HUD (`Section 7.4`).

**9. Data Requirements**
`player_state` (hp, max_hp, stamina, temperature, hunger, thirst, status_effects) in SQLite.

**10. Permissions & Security**
Completely decoupled from Agent Runtime (`Section 1.2 #7`).

**11. Error Handling & Edge Cases**
- User closes World View while in hazardous biome: pause environmental survival decay when World View is inactive (`PROPOSED`) so players aren't harmed while using Dashboard.

**12. Dependencies**
Hard: `W9`, `W23`, `W26`.

**13. Constraints & Limitations**
Casual difficulty only (`Section 8.4`).

**14. Acceptance Criteria**
- `AC-W31-001`: Given a player character taking environmental or combat damage down to 0 HP, when 0 HP is reached, then warning indicators appeared beforehand, no permadeath or full inventory wipe occurs, and running agent tasks continue unaffected.

**15. Verification Method**
Integration Test (`AC-W31-001`).

**16. Open Decisions**
- `PROPOSED`: Pause survival decay when user is in Control Dashboard (`H1`) or World View is closed.

---

### E. Character & Technical Art Systems

#### W32 — Mana

**1. Overview**
World-simulation character resource (`player_state`) consumed by world magic abilities/skills (`Section 9.3 F: Cast`, `K: Magic effects`).

**2. Objective**
Supports world-side magic/ability gameplay while remaining strictly distinct from AI compute resources.

**3. User Stories**
- As a user, I want to use character Mana for world magic abilities without Mana ever affecting or confusing my real AI token budget.

**4. Functional Requirements**
- `FR-W32-001`: `player_state` shall track current/max Mana, deduct Mana on world ability cast, and restore Mana via potions/recovery.
- `FR-W32-002`: Mana shall **never** be coupled to, limit, or represent AI tokens, model usage, or `W42` Compute Budget (`Part II E W32`).

**5. Inputs**
World ability cast inputs, recovery/potion items (`W26`).

**6. Outputs**
Updated `player_state` Mana, cast/magic VFX (`Section 9.3 F, K`), HUD Mana indicator.

**7. Expected Workflow**
1. Player triggers world magic ability.
2. Checks `mana >= cost`.
3. Deducts Mana, executes world effect/VFX; regenerates over time or via potion.

**8. System Components & Interactions**
World Simulation, Combat (`W23`), Inventory (`W26`), HUD.

**9. Data Requirements**
`mana`, `max_mana` in `player_state`.

**10. Permissions & Security**
Zero coupling to Agent Domain or `K5` / `W42`.

**11. Error Handling & Edge Cases**
- Insufficient Mana: show brief world feedback without affecting any agent operation.

**12. Dependencies**
Hard: `W23` / world skills (`Section 8.5`).

**13. Constraints & Limitations**
Must remain clearly labeled and separated from `W42` Compute Budget in UI.

**14. Acceptance Criteria**
- `AC-W32-001`: Given a player with 0 Mana in World View, when they submit an AI agent task, then the AI agent task executes normally without being blocked by Mana; conversely, consuming AI tokens does not reduce character Mana.

**15. Verification Method**
Integration Test (`AC-W32-001`).

**16. Open Decisions**
- `CONFIRMED`: Mana and Compute Budget must remain strictly separate (`Part II E W32`, `Part III 3.3 #8`).

---

#### W33 — Sprite

**1. Overview**
2D pixel-art PNG graphics (`Section 9.2`) with nearest-neighbor filtering representing items, props, flora, buildings, characters, UI icons, and effects, tracked in the Asset Manifest (`Section 9.4`).

**2. Objective**
Ensures crisp, consistent, license-verified pixel art across Craftoria (`Section 9.1`).

**3. User Stories**
- As a developer/artist, I want every sprite registered in the Asset Manifest with verified license and rendered cleanly with nearest-neighbor scaling, so that visuals stay sharp and legally compliant.

**4. Functional Requirements**
- `FR-W33-001`: Sprites shall be rendered in PixiJS with nearest-neighbor texture filtering (`Section 9.2`) and `lowercase-kebab-case` asset naming.
- `FR-W33-002`: Every integrated sprite shall have an entry in the Asset Manifest (`Section 9.4`) with verified license/attribution (`Section 9.5`) and pass technical validation (`Section 9.6`).
- `FR-W33-003`: Failed sprite loads shall fall back to a safe placeholder without crashing World View (`Section 10.2`).

**5. Inputs**
PNG asset files, Asset Manifest (`Section 9.4`), PixiJS asset bundle loader (`Section 9.7`).

**6. Outputs**
Sharp pixel-art textures rendered in PixiJS.

**7. Expected Workflow**
1. Asset added -> validated (`Section 9.6`) and registered in manifest (`Section 9.4`).
2. Loaded on demand by bundle (`Section 9.7`).
3. Rendered in PixiJS with nearest-neighbor filtering (or fallback placeholder on error).

**8. System Components & Interactions**
Presentation Layer (PixiJS), Asset Manifest (`Section 9.4`), Asset Loader (`Section 9.7`).

**9. Data Requirements**
Asset Manifest JSON (`asset_id`, `file_path`, `dimensions`, `license`, `status`, etc. per `Section 9.4`).

**10. Permissions & Security**
License compliance required (`Section 9.5`, `Section 14 #8`); never assume "free" means commercial-use allowed.

**11. Error Handling & Edge Cases**
- Missing/corrupted PNG file: log error (`K3`) and render fallback placeholder without crashing (`Section 10.2`).

**12. Dependencies**
Hard: PixiJS, `Section 9.4–9.7`.

**13. Constraints & Limitations**
`OPEN DECISION`: Final pixel palette and sprite resolution (`Section 15`).

**14. Acceptance Criteria**
- `AC-W33-001`: Given a missing or corrupted sprite PNG referenced by an entity, when World View renders that entity, then a fallback placeholder renders and the application does not crash (`Section 10.2`).

**15. Verification Method**
Visual/UI Test (`AC-W33-001`), Integration Test (`AC-W33-001`).

**16. Open Decisions**
- `OPEN DECISION`: Final pixel palette, sprite resolution, and tile size (`16×16` vs. `32×32`, `Section 15`).

---

#### W34 — Spritesheet

**1. Overview**
Packed multi-frame PNG spritesheets with JSON metadata (`Section 9.2`) supporting minimal character animations (`Idle`, `Walk`, `Run`, `Interact`, `Gather`, `Chop`, `Mine`, `Farm`, `Craft`, `Attack`, `Hurt`, `Cast`, `Death` per `Section 9.3 F`).

**2. Objective**
Delivers expressive entity animations with low GPU draw calls and bounded texture atlas memory (`Section 10.3`).

**3. User Stories**
- As a user, I want smooth pixel-art animations for my character, NPCs, monsters, and agent workers—with an option to reduce or disable animations if needed.

**4. Functional Requirements**
- `FR-W34-001`: Spritesheets shall load PNG + JSON frame metadata into PixiJS animated sprites within bounded texture atlas limits (`Section 10.3`).
- `FR-W34-002`: Users shall be able to reduce or disable decorative animations in settings (`Section 7.5`), and animations shall never block agent execution (`Section 2.3`).

**5. Inputs**
Spritesheet PNG + JSON metadata, entity state transitions, user animation preference (`Section 7.5`).

**6. Outputs**
Animated PixiJS sprites synchronized to entity/agent state.

**7. Expected Workflow**
1. Bundle loader loads spritesheet PNG + JSON.
2. Entity state changes (e.g., `Walk`, `Mine`, or `W38` working).
3. Plays corresponding frame sequence (or static frame if animations reduced/disabled).

**8. System Components & Interactions**
Presentation Layer (PixiJS), Sprite (`W33`), Character/NPC/Worker entities (`W11`–`W13`, `W38`).

**9. Data Requirements**
Spritesheet JSON metadata (`animation` field in Asset Manifest `Section 9.4`).

**10. Permissions & Security**
Subject to `Section 9.5–9.6` license and validation rules.

**11. Error Handling & Edge Cases**
- Missing animation state key in JSON: fall back to `Idle` frame cleanly without crashing.

**12. Dependencies**
Hard: `W33`, PixiJS.

**13. Constraints & Limitations**
Texture atlas sizes must remain bounded for low-end GPUs (`Section 10.3`). `OPEN DECISION`: Final animation frame standard (`Section 15`).

**14. Acceptance Criteria**
- `AC-W34-001`: Given a user toggling "Reduce/Disable Animations" in settings (`Section 7.5`), when World View renders characters and workers, then decorative animations are reduced/disabled while task status text remains visible.

**15. Verification Method**
Visual/UI Test (`AC-W34-001`), Performance Test (atlas memory).

**16. Open Decisions**
- `OPEN DECISION`: Final animation frame count/FPS standard (`Section 15`).

---

#### W35 — Tileset

**1. Overview**
Reusable seamless tile graphics (`Section 9.3 A, D`: grass, dirt, stone, sand, snow, water, lava, cliffs, bridges, paths, transitions) used to construct biomes, settlements, and sub-areas.

**2. Objective**
Builds expansive 2D environments with minimal memory footprint and seamless visual transitions (`Section 9.1`).

**3. User Stories**
- As a user, I want seamless terrain and building tiles across all 8 biomes that render smoothly even on low-end hardware.

**4. Functional Requirements**
- `FR-W35-001`: Tilesets shall use one consistent primary tile size (`Section 9.2`) and pass tile-seam, palette, and pixel-density validation (`Section 9.6`).
- `FR-W35-002`: Tile rendering in PixiJS shall use viewport culling (`Section 10.3`) and biome-grouped lazy loading (`Section 9.7`).

**5. Inputs**
Tileset PNGs, map layer data (`JSON` or map editor format, `Section 9.2`), camera viewport bounds.

**6. Outputs**
Culled tilemap layers rendered in PixiJS.

**7. Expected Workflow**
1. Biome/sub-area bundle loads tileset textures (`Section 9.7`).
2. Renderer determines visible tile bounds from camera viewport.
3. Draws visible tiles with nearest-neighbor filtering.

**8. System Components & Interactions**
Presentation Layer (PixiJS), Biome (`W1`), Overworld (`W6`), Hitbox (`W16`), Asset Loader (`Section 9.7`).

**9. Data Requirements**
Tileset metadata in Asset Manifest (`Section 9.4`) and map data files (`Section 9.2`).

**10. Permissions & Security**
Subject to `Section 9.5–9.6` license and validation checks.

**11. Error Handling & Edge Cases**
- Missing tile ID in map data: render safe fallback tile without crashing.

**12. Dependencies**
Hard: `W33`, PixiJS, `Section 9.6–9.7`.

**13. Constraints & Limitations**
`OPEN DECISION`: Final tile size (`16×16` vs. `32×32`) and map data format (`Section 9.2`, `Section 15`).

**14. Acceptance Criteria**
- `AC-W35-001`: Given a biome map larger than the viewport, when PixiJS renders a frame, then only tiles within the camera viewport (plus small buffer) are rendered and off-screen tiles are culled (`Section 10.3`).

**15. Verification Method**
Performance Test (`AC-W35-001`), Visual/UI Test (seam/nearest-neighbor check).

**16. Open Decisions**
- `OPEN DECISION`: Final tile size (`16×16` vs. `32×32`) and map editor format (`Section 9.2`, `Section 15`).

---

### F. World Experience & Agent Visualization

#### W36 — Farming Simulator

**1. Overview**
Time- and environment-driven simulation advancing crop growth stages, soil hydration, and farm yields over time (`W17`).

**2. Objective**
Powers persistent `W17` Farming mechanics so crops mature naturally over time.

**3. User Stories**
- As a user, I want my planted crops to grow over time and benefit from rain weather (`W9`) without me manually babysitting each tile.

**4. Functional Requirements**
- `FR-W36-001`: Farming Simulator shall update crop growth stages based on elapsed time, hydration state, and `W9` weather (e.g., rain watering exposed plots, `PROPOSED`).
- `FR-W36-002`: Growth timers/states shall persist in `world_state` across restarts.

**5. Inputs**
Elapsed world/real time, planted plot state (`W17`), `W9` weather state.

**6. Outputs**
Updated crop growth stages in `world_state` and refreshed crop sprites (`W33`).

**7. Expected Workflow**
1. Simulation tick or on-load catch-up computes elapsed time for planted plots.
2. Advances growth stages for hydrated crops up to `mature`.
3. Persists updated plot states in SQLite.

**8. System Components & Interactions**
World Simulation, Farming (`W17`), Environment (`W9`), Day-Night Cycle (`W25`).

**9. Data Requirements**
Crop plot timestamps and growth stages in `world_state`.

**10. Permissions & Security**
Lightweight tick budget; never starves Tokio agent workers.

**11. Error Handling & Edge Cases**
- Large offline time gap: advance crops up to `mature` cleanly without negative/overflow timers.

**12. Dependencies**
Hard: `W17`, `W9`. Optional: `W25`.

**13. Constraints & Limitations**
Must never compete with Agent Runtime CPU/DB bandwidth (`Section 10.3`).

**14. Acceptance Criteria**
- `AC-W36-001`: Given a watered planted crop, when sufficient growth time elapses (including across a backend restart), then the crop transitions to `mature` and becomes harvestable (`W17`).

**15. Verification Method**
Integration Test (`AC-W36-001`).

**16. Open Decisions**
- `PROPOSED`: Real-time vs. world-day-based crop growth timing.

---

#### W37 — Automation

**1. Overview**
World-side automated visual systems and representations of real Craftoria backend automation (`F1`–`F9`, `M6`), such as automated workshop stations or scheduled helper animations.

**2. Objective**
Makes background cron jobs, heartbeats, and workflow pipelines visible and inspectable in World View.

**3. User Stories**
- As a user, I want to see an in-world indicator/station animate when my scheduled cron job or workflow pipeline runs in the background, and click it to check real job status.

**4. Functional Requirements**
- `FR-W37-001`: When visualizing backend automation (`F1`–`F9`, `M6`), world automation entities shall be driven strictly by real backend job/workflow events via the World Event Adapter.
- `FR-W37-002`: Inspecting a world automation station shall show real text status (`next_run_at`, `last_run_at`, `status`) and link to Control Dashboard -> Automation.

**5. Inputs**
Backend `scheduled_jobs` / `workflows` events via `H4` / World Event Adapter.

**6. Outputs**
Animated automation station/`W38` worker visuals and text status panel.

**7. Expected Workflow**
1. Backend `F1`/`M6` job starts -> emits event.
2. World Event Adapter activates corresponding world automation visual.
3. On job completion/failure, updates visual state and badge.

**8. System Components & Interactions**
World Event Adapter, Automation & Scheduling (`F1`–`F9`), Workflow Pipelines (`M6`), Worker (`W38`), Workspace (`W41`).

**9. Data Requirements**
Read-only projection mapping `job_id`/`workflow_id` to world visual entity.

**10. Permissions & Security**
Visual state never triggers or falsifies backend job completion (`Section 2.3`).

**11. Error Handling & Edge Cases**
- Job fails in backend: display clear error/warning badge on world station matching `K3`.

**12. Dependencies**
Hard: `Section 2.4` World Event Adapter, `F1`–`F7` / `M6`. Optional: `W38`, `W41`.

**13. Constraints & Limitations**
Background jobs continue running even when World View is closed (`Section 1.2 #4`).

**14. Acceptance Criteria**
- `AC-W37-001`: Given a scheduled `F1` cron job firing in the backend while World View is open, when the job transitions `RUNNING` -> `COMPLETED`, then the mapped world automation station reflects both states in sync with `scheduled_jobs`.

**15. Verification Method**
Integration Test (`AC-W37-001`).

**16. Open Decisions**
- `PROPOSED`: Visual design of automated workshop/cron stations in Hub (`W8`).

---

#### W38 — Worker

**1. Overview**
In-world character entity (`Main Agent` / `Worker`, `Section 9.3 E`) representing an active backend agent assigned to a task or workspace (`W41`).

**2. Objective**
Provides immediate visual feedback of agent activity, idle/working/waiting states, and direct click-to-inspect access (`Section 7.5`).

**3. User Stories**
- As a user, I want to see my active agents represented as pixel-art workers at their workspace stations and click any worker to read its current task status in text.

**4. Functional Requirements**
- `FR-W38-001`: Worker entities representing real agents shall synchronize state (`idle`, `planning`, `running`, `awaiting_approval`, `waiting_for_input`, `completed`, `failed`) from backend `task_events` / `agents` (`E5`, `K7`).
- `FR-W38-002`: Clicking a Worker shall display plain-text task/agent status (`Section 7.5`) and shortcut to Quick Control / Dashboard.
- `FR-W38-003`: Worker animations shall never block or alter backend agent execution (`Section 2.3`).

**5. Inputs**
Backend `Section 5.4` task/agent events, `W41` workspace assignment.

**6. Outputs**
Animated Worker sprite (`W34`), `W15` movement between Hub/Workspace, text status popup (`Section 7.5`).

**7. Expected Workflow**
1. Agent starts task -> World Event Adapter moves Worker to target `W41` Workspace and plays work animation.
2. If task hits `AWAITING_APPROVAL` (`I3`) or `WAITING_FOR_INPUT` (`M3`), Worker displays clear alert indicator.
3. On `COMPLETED`/`FAILED`, updates indicator and returns to idle.

**8. System Components & Interactions**
World Event Adapter (`Section 2.4`), Agent Registry (`E5`), Persistent Task State (`K7`), Pathfinding (`W15`), Spritesheet (`W34`), Workspace (`W41`).

**9. Data Requirements**
Runtime projection mapping `agent_id`/`task_id` -> `world_entity_id`.

**10. Permissions & Security**
Read-only visual projection; task steering/approval actions route through `H3` Gateway.

**11. Error Handling & Edge Cases**
- Missed WebSocket events: on reconnect, reconcile Worker states directly from `K7` backend `tasks` API.

**12. Dependencies**
Hard: `E5`, `K7`, `Section 2.4` World Event Adapter, `W34`. Optional: `W15`, `W41`.

**13. Constraints & Limitations**
Must respect active entity rendering caps (`Section 10.3`).

**14. Acceptance Criteria**
- `AC-W38-001`: Given a backend agent task transitioning `RUNNING` -> `AWAITING_APPROVAL` -> `COMPLETED`, when events arrive at World View, then the corresponding `W38` Worker reflects each state visually and displays accurate text status on click.

**15. Verification Method**
Integration Test (`AC-W38-001`), Visual/UI Test (`AC-W38-001`).

**16. Open Decisions**
- `PROPOSED`: Mapping table between specific tool categories (coding, web search, terminal) and Worker animation states (`Craft`, `Interact`, `Cast`).

---

#### W39 — Complex Task Execution

**1. Overview**
Visualizing multi-stage, multi-agent, or workflow-driven backend tasks (`A2`, `E1`, `M6`) through structured world representations—such as multi-room `W5` Dungeons, `W12` Boss encounters, or multi-worker `W41` Workspace operations.

**2. Objective**
Makes complex, multi-step autonomous execution easy to follow at a glance without reading raw logs.

**3. User Stories**
- As a user, I want complex multi-step agent tasks visualized as multi-stage world progress, while the backend remains the sole authority on task execution and completion.

**4. Functional Requirements**
- `FR-W39-001`: World Event Adapter shall map backend plan steps (`A2`), subagent delegations (`E1`), and workflow stages (`M6`) onto corresponding world stage indicators.
- `FR-W39-002`: Backend execution (`K7`) shall remain 100% independent of whether the user watches or interacts with the world visualization.

**5. Inputs**
`task_events`, `A2` plan step updates, `E1` subagent events, `M6` workflow stage events.

**6. Outputs**
Synchronized world stage/dungeon/worker visualizations and text progress breakdown.

**7. Expected Workflow**
1. Complex task/workflow begins in backend -> emits plan/stage events.
2. World Event Adapter creates/updates linked `W5` Dungeon / `W12` Boss / `W38` Worker stage visuals.
3. Updates progress as backend stages complete; finalizes on `COMPLETED`/`FAILED`.

**8. System Components & Interactions**
World Event Adapter, Multi-Step Reasoning (`A2`), Subagent (`E1`), Workflow (`M6`), Dungeon (`W5`), Boss (`W12`), Worker (`W38`).

**9. Data Requirements**
Read-only mapping of `task_id`/`workflow_run_id` -> world stage visual state.

**10. Permissions & Security**
World visualization cannot mutate or complete backend tasks (`Section 2.3`).

**11. Error Handling & Edge Cases**
- Out-of-order or duplicated stage events: order by sequence/timestamp and deduplicate by `event_id` (`Section 5.4`).

**12. Dependencies**
Hard: `A2`, `K7`, `Section 2.4` World Event Adapter. Optional: `E1`, `M6`, `W5`, `W12`, `W38`.

**13. Constraints & Limitations**
Must degrade cleanly if animations are disabled (`Section 7.5`).

**14. Acceptance Criteria**
- `AC-W39-001`: Given a 3-stage workflow/complex task running in the backend, when Stage 1 and Stage 2 complete and Stage 3 fails in the backend, then the world visualization reflects Stage 1–2 done and Stage 3 failed without reporting task success.

**15. Verification Method**
Integration Test (`AC-W39-001`).

**16. Open Decisions**
- `OPEN DECISION`: User toggle to choose visualization style (e.g., Hub/Workspace workers vs. Dungeon/Quest metaphor) for complex tasks.

---

#### W40 — Artifact

**1. Overview**
In-world visual representation (collectible parcel, scroll, chest, or desk item at `W41` Workspace / `W22` Loot) linked directly to a real deliverable in `G5` Artifact Management.

**2. Objective**
Makes AI-generated deliverables tangible in World View while keeping Artifact Storage (`Section 5.3`) as the authoritative file owner.

**3. User Stories**
- As a user, I want newly generated task reports or files to appear as clickable artifact objects at my project's in-world Workspace so I can open or download them directly.

**4. Functional Requirements**
- `FR-W40-001`: When `G5` registers a new artifact on `Task Completion` (`Section 2.4`), World Event Adapter may spawn a corresponding `W40` visual object linked by `artifact_id`.
- `FR-W40-002`: Clicking a `W40` object in World View shall open a preview/download action backed by `G5` Artifact Storage (`H3`).
- `FR-W40-003`: Dismissing or collecting the visual `W40` object shall never delete the underlying `G5` deliverable file.

**5. Inputs**
`artifact.created` event (`G5`), player click/interact action.

**6. Outputs**
Interactive world artifact sprite (`W33`), preview/download modal backed by `G5`.

**7. Expected Workflow**
1. Task completes and stores file in `G5` (`Section 5.3`).
2. `artifact.created` event spawns `W40` indicator at linked `W41` Workspace (or `W22` Loot).
3. User clicks to preview/download real file via `H3`/`G5`.

**8. System Components & Interactions**
Artifact Management (`G5`), Artifact Storage (`Section 5.3`), World Event Adapter, Workspace (`W41`), Loot (`W22`).

**9. Data Requirements**
Visual pointer (`world_entity_id` <-> `artifact_id`); file owned solely by Artifact Storage.

**10. Permissions & Security**
Download/preview still passes `H3`/`I8` authentication.

**11. Error Handling & Edge Cases**
- Underlying artifact deleted in Dashboard: remove stale `W40` visual pointer cleanly on sync.

**12. Dependencies**
Hard: `G5`, `Section 2.4` World Event Adapter. Optional: `W41`, `W22`.

**13. Constraints & Limitations**
Must never be the sole way to access deliverables (`Section 1.2 #5`).

**14. Acceptance Criteria**
- `AC-W40-001`: Given a completed task producing a report artifact (`G5`), when the user clicks the spawned `W40` object in World View, then it opens/downloads the exact `G5` file; dismissing the world marker leaves the `G5` artifact intact in Dashboard.

**15. Verification Method**
Integration Test (`AC-W40-001`), End-to-End Test (`AC-W40-001`).

**16. Open Decisions**
- `PROPOSED`: Visual decay/archival rule for old `W40` markers so the Hub stays uncluttered.

---

#### W41 — Workspace

**1. Overview**
In-world building or zone (e.g., Workshop, Laboratory, Outpost per `Section 9.3 D`) representing a real backend project workspace (`G1`).

**2. Objective**
Gives each of the user's software/research projects a physical spatial anchor in World View where its `W38` Workers and `W40` Artifacts appear.

**3. User Stories**
- As a user, I want each of my registered projects (`G1`) represented as a Workshop/Lab in World View so I can see at a glance which projects have active agents or new deliverables.

**4. Functional Requirements**
- `FR-W41-001`: Each registered `G1` workspace may map to a designated `W41` world structure/slot in `W8` Hub or Overworld.
- `FR-W41-002`: Inspecting a `W41` structure shall display the real workspace name, path summary, active tasks/workers (`W38`), and recent artifacts (`W40`), with a shortcut to open that workspace in Control Dashboard.

**5. Inputs**
`workspaces` registry (`G1`), `W38`/`W40` activity events, player interaction.

**6. Outputs**
Rendered workspace building (`Section 9.3 D`), active activity indicator, workspace quick-inspect panel.

**7. Expected Workflow**
1. User registers a workspace in `G1`.
2. World assigns/renders a `W41` structure in Hub/world.
3. Active agents working on that `workspace_id` animate around that `W41` structure.

**8. System Components & Interactions**
Workspace Management (`G1`), Hub (`W8`), Worker (`W38`), Artifact (`W40`), Control Dashboard (`H1`).

**9. Data Requirements**
Mapping (`workspace_id` <-> `world_location_id` / coords) in `world_locations` or `world_state`.

**10. Permissions & Security**
Read-only projection of `G1`; deleting/hiding a visual building never deletes project files on disk.

**11. Error Handling & Edge Cases**
- Many workspaces registered: paginate/assign overflow workspaces to an Outpost/Directory board (`PROPOSED`).

**12. Dependencies**
Hard: `G1`, `W8`. Optional: `W38`, `W40`.

**13. Constraints & Limitations**
Must stay synchronized when workspaces are added or removed in Dashboard.

**14. Acceptance Criteria**
- `AC-W41-001`: Given two registered workspaces `Alpha` and `Beta` (`G1`), when an agent runs a task in `Alpha`, then `W38` Worker activity appears at `Alpha`'s `W41` structure and inspecting it shows `Alpha`'s real task status.

**15. Verification Method**
Integration Test (`AC-W41-001`), Visual/UI Test (`AC-W41-001`).

**16. Open Decisions**
- `PROPOSED`: Max visual workspace buildings in Hub before overflow directory.

---

#### W42 — Compute Budget

**1. Overview**
Real platform resource budgeting and visualization for AI execution—token caps, provider spend limits, and concurrency quotas—backed directly by `K5` (Token & Cost Tracking) and `L5` (Configuration).

**2. Objective**
Protects users from runaway AI costs in autonomous loops (`A1`), subagents (`E1`), heartbeats (`F6`), and batches (`M5`), while surfacing real budget usage in Dashboard and HUD/Quick Control.

**3. User Stories**
- As a user, I want to set token or cost budgets for my agents and see real budget usage clearly separated from character Mana (`W32`), so that autonomous tasks never overspend unexpectedly.

**4. Functional Requirements**
- `FR-W42-001`: Compute Budget shall enforce configured token/cost caps using real `K5` usage data before dispatching new model calls (`A1`, `A6`, `F6`, `M5`).
- `FR-W42-002`: Reaching warning thresholds shall emit `H8` notifications; reaching hard budget caps shall pause/halt further paid model calls cleanly (`PAUSED` or `FAILED` with budget-exceeded reason).
- `FR-W42-003`: Compute Budget shall be **strictly separate from `W32` (Mana)** and never use simulated game values (`Part II F W42`, `Part III 3.3 #8`).

**5. Inputs**
Configured budget limits (`L5`/Dashboard), real usage totals from `K5`.

**6. Outputs**
Budget check pass/block decision, `H8` threshold alerts, real budget meter in Dashboard / Quick Control / optional HUD.

**7. Expected Workflow**
1. User configures daily/monthly/per-task token or cost budget.
2. Before each model call (`A1`/`A6`), runtime checks remaining `W42` budget against `K5`.
3. Updates usage after response (`K5`); warns or pauses if cap reached.

**8. System Components & Interactions**
Token & Cost Tracking (`K5`), Configuration (`L5`), Agent Runtime (`A1`), Provider Router (`A6`), Notifications (`H8`), Quick Control / Dashboard (`H1`).

**9. Data Requirements**
Budget policies (scope, max_tokens, max_cost, period, action_on_exceed) in SQLite/`L5`.

**10. Permissions & Security**
Only authenticated owner (`I8`, `I9`) may raise or disable budget caps; agents cannot modify their own budget.

**11. Error Handling & Edge Cases**
- Local zero-cost provider (e.g., Ollama): still track token budget if token cap is set, with zero monetary spend (`K5`).

**12. Dependencies**
Hard: `K5`, `L5`, `A6`. Optional: `H8`, `F6`, `M5`.

**13. Constraints & Limitations**
In-flight single provider request cannot be aborted mid-token for exact cent precision, so soft/pre-call checks are used (`PROPOSED`).

**14. Acceptance Criteria**
- `AC-W42-001`: Given a configured Compute Budget cap that has been reached according to `K5`, when an agent or `F6` Heartbeat attempts another paid model call, then the call is blocked, the task pauses/halts with a budget-exceeded notice, and `W32` Mana remains completely independent.

**15. Verification Method**
Integration Test (`AC-W42-001`), Unit Test (budget threshold evaluation).

**16. Open Decisions**
- `OPEN DECISION`: Default budget periods (per-task, daily, monthly) and default action on exceed (`PAUSED` vs. `FAILED`).

---

## 9. Agent-World Integration Requirements

Craftoria's Agent Domain and World Domain communicate exclusively through a one-way, event-driven projection layer (**World Event Adapter**, `Section 2.4`).

1. **Authoritative Source of Truth:** Backend `tasks`, `task_events`, and `subagent_runs` (`K7`) are the sole source of truth for agent execution. World Simulation (`W1`–`W42`) never mutates task state or determines task success (`Section 1.2 #2`, `Section 2.3`).
2. **Conceptual Mapping Boundaries:**
   - `W21` Quest <-> `A1`/`M2` Task/Goal (visually distinguished between `world` quests and `agent_linked` tasks).
   - `W5` Dungeon / `W39` Complex Task Execution <-> `A2`/`M6` Multi-stage task/workflow.
   - `W12` Boss <-> Difficult task or major execution milestone.
   - `W13` Subagent <-> `E1` Delegated subagent run.
   - `W38` Worker <-> `E5` Active agent entity.
   - `W22` Loot / `W40` Artifact <-> `G5` Authoritative deliverable in Artifact Storage (`Section 5.3`).
   - `W41` Workspace <-> `G1` Authoritative project workspace.
   - `W37` Automation <-> `F1`–`F9`/`M6` Scheduled/automated backend operations.
   - `W42` Compute Budget <-> `K5` Real token/cost accounting (strictly separate from `W32` Mana).
3. **Non-Blocking Autonomy:** Closing World View, disabling animations (`Section 7.5`), or losing in `W23` Combat / `W31` Survival never interrupts, pauses, or fails backend tasks (`Section 1.2 #4, #7`).
4. **Non-Gating Progression:** `W29` XP, `W30` Level, and `W1` Biome unlocks never gate any Agent Domain capability (`A1`–`M9`, `Section 1.2 #6`).
5. **Event Traceability & Idempotency:** Every mapped world event references `event_id` and `correlation_id` (`Section 5.4`), and Progression rewards deduplicate by `event_id` (`Section 10.2`).

---

## 10. Cross-Feature Dependencies

Key hard architectural dependency chains across the 153 features:
- **Foundation Chain:** `L5` (Config) + `Section 5.1` (SQLite/SQLx) + `H3` (Axum Gateway) -> `I8` (Authentication) -> `I9` (Authorization) -> `H4` (WebSocket) & `H1` (Web UI).
- **Security Baseline (Required before Phase 2 Tool Execution):** `I4` (Secrets) + `I6` (Workspace Isolation) + `I1` (Permission Profiles) + `I2` (Allow/Deny Lists) + `I3` (Approval System) + `I7` (Audit Logs) + `I10` (Prompt-Injection Defense).
- **Agent Execution Chain:** `L2` (Provider Adapters) -> `A6` (Provider Router) -> `A4` (Context Management) -> `A1` (Tool-Calling Loop) + `A3` (Tool Calling) + `D1` (Tool Registry) + `K7` (Persistent Task State).
- **Multi-Agent & Workflow Chain:** `A1` + `E3` (Agent Isolation) + `E4`–`E5` (Roles/Registry) -> `E1` (Subagent Delegation) -> `E2` (Parallel Execution) + `E8` (Result Aggregation) + `E9` (Parent-Child Tracking) -> `M6` (Workflow Pipelines).
- **World & Visualization Chain:** `W33`–`W35` (Sprites/Spritesheets/Tilesets) + `W15`–`W16` (Pathfinding/Hitbox) -> `W6` (Overworld) & `W1` (Biomes) + `W8` (Hub) -> `W13`/`W38` (Subagent/Worker) + `W40`–`W41` (Artifact/Workspace) driven by `Section 2.4` World Event Adapter.

---

## 11. Security & Reliability Requirements

1. **Default Deny & Least Privilege (`Section 6.1`):** Unpermitted tools (`D9`, `I2`), unvalidated skills (`C6`), newly installed MCP servers (`D7`), and newly installed plugins (`L1`) are denied/disabled until validated and explicitly permitted.
2. **Approval Gate Integrity (`Section 4.4`, `I3`):** High autonomy settings never bypass `High`-risk approval gates.
3. **Secret Isolation (`I4`, `Section 12.3`):** Secrets never enter LLM prompts, logs (`D11`, `K2`, `I7`), exports (`M8`, `L6`), child process environments (`I5`), or plaintext backups (`M9`).
4. **Workspace & Subagent Containment (`I6`, `E3`):** Canonical path checks block symlink/`..` escapes; subagents cannot escalate permissions beyond their assigned profile.
5. **Single-Writer SQLite Concurrency (`Section 5.1`):** Parallel subagents (`E2`), background jobs (`F3`), and world updates must coordinate SQLite WAL writes cleanly (e.g., via serialized write queue) to prevent `SQLITE_BUSY` failures.
6. **Restart & Crash Recovery (`K6`, `K7`, `F7`, `Section 10.2`):** Tasks, scheduled jobs, approvals, custom map pins, and world state survive restarts and Docker container replacements without duplicating progression rewards.

---

## 12. Acceptance Criteria Summary

| Scope | Features | Functional Requirements (`FR-*`) | Acceptance Criteria (`AC-*`) | Mapped Verification Checks |
|---|---:|---:|---:|---:|
| **Agent Features (A–M)** | 111 | 238 | 141 | 177 |
| **World Features (W1–W42)** | 42 | 95 | 44 | 69 |
| **Grand Total** | **153** | **333** | **185** | **246** |

Breakdown of mapped verification methods across all 153 features:
- **Integration Tests:** 133
- **Security Tests:** 44
- **Unit Tests:** 26
- **End-to-End Tests:** 21
- **Visual/UI Tests:** 17
- **Performance Tests:** 5
- **Total Mapped Verification Entries:** 246

---

## 13. Requirement Traceability Matrix

| Feature ID | Feature Name | Functional Requirements | Acceptance Criteria | Verification Methods |
|---|---|---|---|---|
| A1 | Autonomous Tool-Calling Loop | FR-A1-001, FR-A1-002, FR-A1-003 | AC-A1-001, AC-A1-002, AC-A1-003 | Integration Test (`AC-A1-001`, `AC-A1-002`), End-to-End Test (`AC-A1-003`). |
| A2 | Multi-Step Reasoning | FR-A2-001, FR-A2-002 | AC-A2-001, AC-A2-002 | Integration Test (`AC-A2-001`, `AC-A2-002`). |
| A3 | Tool Calling | FR-A3-001, FR-A3-002, FR-A3-003 | AC-A3-001, AC-A3-002, AC-A3-003 | Unit Test (`AC-A3-003`), Integration Test (`AC-A3-001`), Security Test (`AC-A3-002`). |
| A4 | Context Management | FR-A4-001, FR-A4-002, FR-A4-003 | AC-A4-001, AC-A4-002 | Integration Test (`AC-A4-001`, `AC-A4-002`). |
| A5 | Context Compaction | FR-A5-001, FR-A5-002 | AC-A5-001 | Integration Test (`AC-A5-001`). |
| A6 | Provider Router | FR-A6-001, FR-A6-002 | AC-A6-001, AC-A6-002 | Unit Test (`AC-A6-001`), Integration Test (`AC-A6-002`). |
| A7 | Model Fallback | FR-A7-001, FR-A7-002 | AC-A7-001, AC-A7-002 | Integration Test (`AC-A7-001`, `AC-A7-002`). |
| A8 | Response Streaming | FR-A8-001, FR-A8-002 | AC-A8-001 | Integration Test (`AC-A8-001`), End-to-End Test (`AC-A8-001`). |
| A9 | Session Management | FR-A9-001, FR-A9-002 | AC-A9-001 | Integration Test (`AC-A9-001`). |
| A10 | Conversation History | FR-A10-001, FR-A10-002 | AC-A10-001 | Integration Test (`AC-A10-001`). |
| B1 | Persistent Memory | FR-B1-001, FR-B1-002 | AC-B1-001 | Integration Test (`AC-B1-001`). |
| B2 | User Memory | FR-B2-001, FR-B2-002 | AC-B2-001 | Integration Test (`AC-B2-001`). |
| B3 | Project Memory | FR-B3-001, FR-B3-002 | AC-B3-001 | Security Test (`AC-B3-001`), Integration Test (`AC-B3-001`). |
| B4 | Session Memory | FR-B4-001, FR-B4-002 | AC-B4-001 | Integration Test (`AC-B4-001`). |
| B5 | Memory Search | FR-B5-001, FR-B5-002 | AC-B5-001 | Integration Test (`AC-B5-001`), Security Test (`AC-B5-001`). |
| B6 | Memory Curation, Update & Isolation | FR-B6-001, FR-B6-002 | AC-B6-001, AC-B6-002 | Integration Test (`AC-B6-001`), Security Test (`AC-B6-002`). |
| C1 | SKILL.md Standard | FR-C1-001, FR-C1-002 | AC-C1-001, AC-C1-002 | Unit Test (`AC-C1-001`, `AC-C1-002`). |
| C2 | Dynamic Loading | FR-C2-001, FR-C2-002, FR-C2-003 | AC-C2-001, AC-C2-002 | Integration Test (`AC-C2-001`, `AC-C2-002`). |
| C3 | Progressive Disclosure | FR-C3-001, FR-C3-002 | AC-C3-001 | Integration Test (`AC-C3-001`). |
| C4 | Skill Discovery | FR-C4-001, FR-C4-002 | AC-C4-001 | Integration Test (`AC-C4-001`). |
| C5 | Skill Installation, Management & Custom Skills | FR-C5-001, FR-C5-002, FR-C5-003 | AC-C5-001, AC-C5-002 | Integration Test (`AC-C5-002`), Security Test (`AC-C5-001`). |
| C6 | Skill Validation | FR-C6-001, FR-C6-002, FR-C6-003 | AC-C6-001 | Unit Test (`AC-C6-001`), Security Test (`AC-C6-001`). |
| D1 | Tool Registry | FR-D1-001, FR-D1-002 | AC-D1-001 | Unit Test (`AC-D1-001`), Security Test (`AC-D1-001`). |
| D2 | Filesystem Tools | FR-D2-001, FR-D2-002, FR-D2-003 | AC-D2-001, AC-D2-002 | Security Test (`AC-D2-001`), Integration Test (`AC-D2-002`). |
| D3 | Terminal Tools | FR-D3-001, FR-D3-002, FR-D3-003 | AC-D3-001, AC-D3-002 | Security Test (`AC-D3-001`), Integration Test (`AC-D3-002`). |
| D4 | Process Management | FR-D4-001, FR-D4-002 | AC-D4-001 | Integration Test (`AC-D4-001`). |
| D5 | Web Search & Fetch | FR-D5-001, FR-D5-002, FR-D5-003 | AC-D5-001, AC-D5-002 | Integration Test (`AC-D5-001`, `AC-D5-002`), Security Test (`AC-D5-001`). |
| D6 | Browser Automation | FR-D6-001, FR-D6-002 | AC-D6-001 | Integration Test (`AC-D6-001`), Security Test (`I10` isolation). |
| D7 | MCP Integration | FR-D7-001, FR-D7-002 | AC-D7-001, AC-D7-002 | Integration Test (`AC-D7-001`, `AC-D7-002`), Security Test (`AC-D7-001`). |
| D8 | Custom Tools | FR-D8-001, FR-D8-002 | AC-D8-001 | Integration Test (`AC-D8-001`). |
| D9 | Tool Permissions | FR-D9-001, FR-D9-002 | AC-D9-001 | Security Test (`AC-D9-001`), Unit Test (`AC-D9-001`). |
| D10 | Tool Discovery | FR-D10-001, FR-D10-002 | AC-D10-001 | Integration Test (`AC-D10-001`), Security Test (`AC-D10-001`). |
| D11 | Execution Logs | FR-D11-001, FR-D11-002 | AC-D11-001 | Security Test (`AC-D11-001`), Integration Test (`AC-D11-001`). |
| E1 | Subagent Delegation | FR-E1-001, FR-E1-002, FR-E1-003 | AC-E1-001, AC-E1-002 | Integration Test (`AC-E1-001`), Security Test (`AC-E1-002`). |
| E2 | Parallel Execution | FR-E2-001, FR-E2-002 | AC-E2-001 | Integration Test (`AC-E2-001`), Performance Test (`AC-E2-001`). |
| E3 | Agent Isolation | FR-E3-001, FR-E3-002 | AC-E3-001 | Security Test (`AC-E3-001`), Integration Test (`AC-E3-001`). |
| E4 | Agent Roles | FR-E4-001, FR-E4-002 | AC-E4-001 | Integration Test (`AC-E4-001`). |
| E5 | Agent Registry | FR-E5-001, FR-E5-002 | AC-E5-001 | Integration Test (`AC-E5-001`). |
| E6 | Agent Communication | FR-E6-001, FR-E6-002 | AC-E6-001 | Integration Test (`AC-E6-001`). |
| E7 | Agent Lifecycle | FR-E7-001, FR-E7-002 | AC-E7-001 | Unit Test (state transitions), Integration Test (`AC-E7-001`). |
| E8 | Result Aggregation | FR-E8-001, FR-E8-002 | AC-E8-001 | Integration Test (`AC-E8-001`). |
| E9 | Parent-Child Tracking | FR-E9-001, FR-E9-002, FR-E9-003 | AC-E9-001 | Integration Test (`AC-E9-001`). |
| F1 | Cron Jobs | FR-F1-001, FR-F1-002 | AC-F1-001, AC-F1-002 | Unit Test (`AC-F1-002`), Integration Test (`AC-F1-001`). |
| F2 | One-Time & Recurring Jobs | FR-F2-001, FR-F2-002 | AC-F2-001 | Integration Test (`AC-F2-001`). |
| F3 | Background Tasks | FR-F3-001, FR-F3-002 | AC-F3-001 | End-to-End Test (`AC-F3-001`), Integration Test (`AC-F3-001`). |
| F4 | Event Hooks | FR-F4-001, FR-F4-002 | AC-F4-001, AC-F4-002 | Integration Test (`AC-F4-001`, `AC-F4-002`). |
| F5 | Webhooks | FR-F5-001, FR-F5-002 | AC-F5-001, AC-F5-002 | Integration Test (`AC-F5-001`), Security Test (`AC-F5-002`). |
| F6 | Heartbeat | FR-F6-001, FR-F6-002 | AC-F6-001 | Integration Test (`AC-F6-001`). |
| F7 | Persistent Job State | FR-F7-001, FR-F7-002 | AC-F7-001 | Integration Test (`AC-F7-001`), End-to-End Test (`Section 10.2` Docker volume check). |
| F8 | Retry Mechanism | FR-F8-001, FR-F8-002 | AC-F8-001, AC-F8-002 | Unit Test (`AC-F8-001`, `AC-F8-002`). |
| F9 | Pause & Resume | FR-F9-001, FR-F9-002 | AC-F9-001 | Integration Test (`AC-F9-001`), End-to-End Test (`AC-F9-001`). |
| G1 | Workspace Management | FR-G1-001, FR-G1-002 | AC-G1-001 | Integration Test (`AC-G1-001`). |
| G2 | File Read, Write & Edit | FR-G2-001, FR-G2-002 | AC-G2-001 | Integration Test (`AC-G2-001`). |
| G3 | Patch Management | FR-G3-001, FR-G3-002 | AC-G3-001 | Unit Test (`AC-G3-001`), Integration Test (`AC-G3-001`). |
| G4 | Git Integration | FR-G4-001, FR-G4-002 | AC-G4-001, AC-G4-002 | Integration Test (`AC-G4-001`), Security Test (`AC-G4-002`). |
| G5 | Artifact Management | FR-G5-001, FR-G5-002 | AC-G5-001 | Integration Test (`AC-G5-001`), End-to-End Test (`AC-G5-001`). |
| G6 | File Context References | FR-G6-001, FR-G6-002 | AC-G6-001 | Integration Test (`AC-G6-001`), Security Test (`I6` boundary). |
| G7 | Automatic Checkpoint | FR-G7-001, FR-G7-002 | AC-G7-001 | Integration Test (`AC-G7-001`). |
| G8 | Rollback | FR-G8-001, FR-G8-002 | AC-G8-001 | Integration Test (`AC-G8-001`). |
| H1 | Web UI | FR-H1-001, FR-H1-002, FR-H1-003 | AC-H1-001, AC-H1-002 | Visual/UI Test (`AC-H1-001`, `AC-H1-002`), End-to-End Test (`AC-H1-001`, `AC-H1-002`). |
| H2 | Chat Interface | FR-H2-001, FR-H2-002 | AC-H2-001 | End-to-End Test (`AC-H2-001`), Visual/UI Test (`AC-H2-001`). |
| H3 | Centralized Gateway | FR-H3-001, FR-H3-002 | AC-H3-001 | Integration Test (`AC-H3-001`), Security Test (`AC-H3-001`). |
| H4 | WebSocket | FR-H4-001, FR-H4-002 | AC-H4-001, AC-H4-002 | Security Test (`AC-H4-001`), Integration Test (`AC-H4-002`). |
| H5 | Telegram Integration | FR-H5-001, FR-H5-002 | AC-H5-001 | Integration Test (`AC-H5-001`), Security Test (`AC-H5-001`). |
| H6 | Discord Integration | FR-H6-001, FR-H6-002 | AC-H6-001 | Security Test (`AC-H6-001`), Integration Test (allowlisted flow). |
| H7 | WhatsApp Integration | FR-H7-001, FR-H7-002 | AC-H7-001 | Integration Test (`AC-H7-001`), Security Test (`AC-H7-001`). |
| H8 | Notifications | FR-H8-001, FR-H8-002 | AC-H8-001 | Integration Test (`AC-H8-001`), Visual/UI Test (`Section 7.1–7.2`). |
| H9 | Multi-Channel Sessions | FR-H9-001, FR-H9-002 | AC-H9-001 | Integration Test (`AC-H9-001`). |
| H10 | Device Authentication | FR-H10-001, FR-H10-002 | AC-H10-001 | Security Test (`AC-H10-001`), Integration Test (`AC-H10-001`). |
| I1 | Permission Profiles | FR-I1-001, FR-I1-002 | AC-I1-001 | Security Test (`AC-I1-001`), Unit Test (`AC-I1-001`). |
| I2 | Allow/Deny Tool Lists | FR-I2-001, FR-I2-002 | AC-I2-001 | Unit Test (`AC-I2-001`), Security Test (`AC-I2-001`). |
| I3 | Approval System | FR-I3-001, FR-I3-002, FR-I3-003 | AC-I3-001, AC-I3-002 | Security Test (`AC-I3-001`, `AC-I3-002`), Integration Test (`AC-I3-001`). |
| I4 | Secret Management | FR-I4-001, FR-I4-002, FR-I4-003 | AC-I4-001, AC-I4-002 | Security Test (`AC-I4-001`, `AC-I4-002`). |
| I5 | Sandbox Execution | FR-I5-001, FR-I5-002 | AC-I5-001 | Security Test (`AC-I5-001`). |
| I6 | Workspace Isolation | FR-I6-001, FR-I6-002 | AC-I6-001 | Security Test (`AC-I6-001`), Unit Test (`AC-I6-001`). |
| I7 | Audit Logs | FR-I7-001, FR-I7-002 | AC-I7-001 | Security Test (`AC-I7-001`), Integration Test (`AC-I7-001`). |
| I8 | Authentication | FR-I8-001, FR-I8-002 | AC-I8-001 | Security Test (`AC-I8-001`), Integration Test (`AC-I8-001`). |
| I9 | Authorization | FR-I9-001, FR-I9-002 | AC-I9-001 | Security Test (`AC-I9-001`). |
| I10 | Prompt-Injection Defense | FR-I10-001, FR-I10-002 | AC-I10-001 | Security Test (`AC-I10-001`), Integration Test (`AC-I10-001`). |
| J1 | Image Understanding & Input | FR-J1-001, FR-J1-002 | AC-J1-001, AC-J1-002 | Integration Test (`AC-J1-001`, `AC-J1-002`). |
| J2 | Vision | FR-J2-001, FR-J2-002 | AC-J2-001 | Integration Test (`AC-J2-001`). |
| J3 | Image Generation | FR-J3-001, FR-J3-002 | AC-J3-001 | Integration Test (`AC-J3-001`). |
| J4 | Audio Input | FR-J4-001, FR-J4-002 | AC-J4-001 | Integration Test (`AC-J4-001`). |
| J5 | Speech-to-Text | FR-J5-001, FR-J5-002 | AC-J5-001 | Integration Test (`AC-J5-001`). |
| J6 | Text-to-Speech | FR-J6-001, FR-J6-002 | AC-J6-001 | Integration Test (`AC-J6-001`). |
| J7 | Document Processing | FR-J7-001, FR-J7-002 | AC-J7-001 | Integration Test (`AC-J7-001`), Security Test (`I10` / malformed file handling). |
| K1 | Distributed Tracing | FR-K1-001, FR-K1-002 | AC-K1-001 | Integration Test (`AC-K1-001`). |
| K2 | Structured Logs | FR-K2-001, FR-K2-002 | AC-K2-001 | Security Test (`AC-K2-001`), Unit Test (`AC-K2-001`). |
| K3 | Error Tracking | FR-K3-001, FR-K3-002 | AC-K3-001 | Integration Test (`AC-K3-001`). |
| K4 | Runtime Monitoring | FR-K4-001, FR-K4-002 | AC-K4-001 | Integration Test (`AC-K4-001`). |
| K5 | Token & Cost Tracking | FR-K5-001, FR-K5-002 | AC-K5-001 | Unit Test (cost calculation), Integration Test (`AC-K5-001`). |
| K6 | Task Recovery | FR-K6-001, FR-K6-002 | AC-K6-001 | Integration Test (`AC-K6-001`), End-to-End Test (`Section 10.2` restart scenario). |
| K7 | Persistent Task State | FR-K7-001, FR-K7-002 | AC-K7-001 | Integration Test (`AC-K7-001`). |
| K8 | Health Checks | FR-K8-001, FR-K8-002 | AC-K8-001 | Integration Test (`AC-K8-001`), End-to-End Test (Docker healthcheck). |
| K9 | Debugging UI | FR-K9-001, FR-K9-002 | AC-K9-001 | Visual/UI Test (`AC-K9-001`), End-to-End Test (`AC-K9-001`). |
| L1 | Plugin System & Lifecycle | FR-L1-001, FR-L1-002 | AC-L1-001, AC-L1-002 | Security Test (`AC-L1-001`), Integration Test (`AC-L1-002`). |
| L2 | Provider Adapters & Custom Providers | FR-L2-001, FR-L2-002 | AC-L2-001 | Integration Test (`AC-L2-001`), Unit Test (adapter normalization). |
| L3 | API Server & OpenAI-Compatible API | FR-L3-001, FR-L3-002 | AC-L3-001 | Integration Test (`AC-L3-001`), Security Test (`I8` enforcement). |
| L4 | CLI | FR-L4-001, FR-L4-002 | AC-L4-001 | Integration Test (`AC-L4-001`). |
| L5 | Configuration System | FR-L5-001, FR-L5-002 | AC-L5-001 | Unit Test (`AC-L5-001`). |
| L6 | Import & Export | FR-L6-001, FR-L6-002 | AC-L6-001 | Integration Test (`AC-L6-001`), Security Test (`AC-L6-001`). |
| L7 | Extension SDK | FR-L7-001, FR-L7-002 | AC-L7-001 | Integration Test (`AC-L7-001`). |
| M1 | Self-Learning Skills | FR-M1-001, FR-M1-002, FR-M1-003 | AC-M1-001, AC-M1-002 | Security Test (`AC-M1-001`, `AC-M1-002`), Integration Test (`AC-M1-001`). |
| M2 | Goal Management | FR-M2-001, FR-M2-002 | AC-M2-001 | Integration Test (`AC-M2-001`). |
| M3 | Human-in-the-Loop / Clarify | FR-M3-001, FR-M3-002 | AC-M3-001 | Integration Test (`AC-M3-001`), End-to-End Test (`AC-M3-001`). |
| M4 | Session Steering | FR-M4-001, FR-M4-002 | AC-M4-001 | Integration Test (`AC-M4-001`), End-to-End Test (`Section 10.2` user cancellation). |
| M5 | Batch Execution | FR-M5-001, FR-M5-002 | AC-M5-001 | Integration Test (`AC-M5-001`). |
| M6 | Workflow Pipelines | FR-M6-001, FR-M6-002 | AC-M6-001 | Integration Test (`AC-M6-001`), Unit Test (cycle/DAG validation). |
| M7 | Tool Schema Discovery | FR-M7-001, FR-M7-002 | AC-M7-001 | Unit Test (`AC-M7-001`), Integration Test (`AC-M7-001`). |
| M8 | Data Export | FR-M8-001, FR-M8-002 | AC-M8-001 | Integration Test (`AC-M8-001`), Security Test (`AC-M8-001`). |
| M9 | Backup & Restore | FR-M9-001, FR-M9-002, FR-M9-003 | AC-M9-001, AC-M9-002 | Integration Test (`AC-M9-001`, `AC-M9-002`), Security Test (`AC-M9-001`), End-to-End Test (`Section 12.4` restore testing). |
| W1 | Biome | FR-W1-001, FR-W1-002, FR-W1-003 | AC-W1-001, AC-W1-002 | Integration Test (`AC-W1-001`), Visual/UI Test (`AC-W1-002`), End-to-End Test (`Section 10.2` locked biome). |
| W2 | Village | FR-W2-001, FR-W2-002 | AC-W2-001 | Integration Test (`AC-W2-001`), Visual/UI Test (`AC-W2-001`). |
| W3 | Town | FR-W3-001, FR-W3-002 | AC-W3-001 | Integration Test (`AC-W3-001`). |
| W4 | Cave | FR-W4-001, FR-W4-002 | AC-W4-001 | Integration Test (`AC-W4-001`). |
| W5 | Dungeon | FR-W5-001, FR-W5-002 | AC-W5-001 | Integration Test (`AC-W5-001`), End-to-End Test (`AC-W5-001`). |
| W6 | Overworld | FR-W6-001, FR-W6-002 | AC-W6-001 | Performance Test (`AC-W6-001` culling), Integration Test (coordinate consistency). |
| W7 | Secret Area | FR-W7-001, FR-W7-002 | AC-W7-001 | Integration Test (`AC-W7-001`). |
| W8 | Hub | FR-W8-001, FR-W8-002 | AC-W8-001 | Visual/UI Test (`AC-W8-001`), End-to-End Test (`AC-W8-001`). |
| W9 | Environment | FR-W9-001, FR-W9-002 | AC-W9-001 | Integration Test (`AC-W9-001`), Visual/UI Test (weather VFX + reduced animation toggle). |
| W10 | Procedural Generation | FR-W10-001, FR-W10-002 | AC-W10-001 | Unit Test (determinism & connectivity), Integration Test (`AC-W10-001`). |
| W11 | NPC | FR-W11-001, FR-W11-002 | AC-W11-001 | Integration Test (`AC-W11-001`), Visual/UI Test (dialogue/prompt). |
| W12 | Boss | FR-W12-001, FR-W12-002 | AC-W12-001 | Integration Test (`AC-W12-001`). |
| W13 | Subagent | FR-W13-001, FR-W13-002, FR-W13-003 | AC-W13-001 | Integration Test (`AC-W13-001`), End-to-End Test (`AC-W13-001`). |
| W14 | Guild | FR-W14-001, FR-W14-002 | AC-W14-001 | Integration Test (`AC-W14-001`), Visual/UI Test (`AC-W14-001`). |
| W15 | Pathfinding | FR-W15-001, FR-W15-002 | AC-W15-001 | Unit Test (`AC-W15-001`), Performance Test (pathfinding step budget). |
| W16 | Hitbox | FR-W16-001, FR-W16-002 | AC-W16-001 | Unit Test (`AC-W16-001`), Integration Test (`AC-W16-001`). |
| W17 | Farming | FR-W17-001, FR-W17-002 | AC-W17-001 | Integration Test (`AC-W17-001`). |
| W18 | Crafting | FR-W18-001, FR-W18-002 | AC-W18-001 | Unit Test (recipe validation), Integration Test (`AC-W18-001`). |
| W19 | Gathering | FR-W19-001, FR-W19-002 | AC-W19-001 | Integration Test (`AC-W19-001`). |
| W20 | Mining | FR-W20-001, FR-W20-002 | AC-W20-001 | Integration Test (`AC-W20-001`). |
| W21 | Quest | FR-W21-001, FR-W21-002, FR-W21-003 | AC-W21-001, AC-W21-002 | Integration Test (`AC-W21-001`), Visual/UI Test (`AC-W21-002`). |
| W22 | Loot | FR-W22-001, FR-W22-002 | AC-W22-001 | Integration Test (`AC-W22-001`). |
| W23 | Combat | FR-W23-001, FR-W23-002, FR-W23-003 | AC-W23-001 | Integration Test (`AC-W23-001`), End-to-End Test (`AC-W23-001`). |
| W24 | Exploration | FR-W24-001, FR-W24-002 | AC-W24-001 | Integration Test (`AC-W24-001`), End-to-End Test (`Section 10.2` custom pins). |
| W25 | Day-Night Cycle | FR-W25-001, FR-W25-002 | AC-W25-001 | Integration Test (`AC-W25-001`), Visual/UI Test (`AC-W25-001`). |
| W26 | Inventory | FR-W26-001, FR-W26-002, FR-W26-003 | AC-W26-001 | Integration Test (`AC-W26-001`). |
| W27 | Equipment | FR-W27-001, FR-W27-002 | AC-W27-001 | Integration Test (`AC-W27-001`). |
| W28 | Resource | FR-W28-001, FR-W28-002 | AC-W28-001 | Unit Test (`AC-W28-001`), Integration Test (`AC-W28-001`). |
| W29 | XP | FR-W29-001, FR-W29-002, FR-W29-003 | AC-W29-001 | Integration Test (`AC-W29-001`), Unit Test (level-up calculation). |
| W30 | Level | FR-W30-001, FR-W30-002 | AC-W30-001 | Integration Test (`AC-W30-001`). |
| W31 | HP | FR-W31-001, FR-W31-002, FR-W31-003 | AC-W31-001 | Integration Test (`AC-W31-001`). |
| W32 | Mana | FR-W32-001, FR-W32-002 | AC-W32-001 | Integration Test (`AC-W32-001`). |
| W33 | Sprite | FR-W33-001, FR-W33-002, FR-W33-003 | AC-W33-001 | Visual/UI Test (`AC-W33-001`), Integration Test (`AC-W33-001`). |
| W34 | Spritesheet | FR-W34-001, FR-W34-002 | AC-W34-001 | Visual/UI Test (`AC-W34-001`), Performance Test (atlas memory). |
| W35 | Tileset | FR-W35-001, FR-W35-002 | AC-W35-001 | Performance Test (`AC-W35-001`), Visual/UI Test (seam/nearest-neighbor check). |
| W36 | Farming Simulator | FR-W36-001, FR-W36-002 | AC-W36-001 | Integration Test (`AC-W36-001`). |
| W37 | Automation | FR-W37-001, FR-W37-002 | AC-W37-001 | Integration Test (`AC-W37-001`). |
| W38 | Worker | FR-W38-001, FR-W38-002, FR-W38-003 | AC-W38-001 | Integration Test (`AC-W38-001`), Visual/UI Test (`AC-W38-001`). |
| W39 | Complex Task Execution | FR-W39-001, FR-W39-002 | AC-W39-001 | Integration Test (`AC-W39-001`). |
| W40 | Artifact | FR-W40-001, FR-W40-002, FR-W40-003 | AC-W40-001 | Integration Test (`AC-W40-001`), End-to-End Test (`AC-W40-001`). |
| W41 | Workspace | FR-W41-001, FR-W41-002 | AC-W41-001 | Integration Test (`AC-W41-001`), Visual/UI Test (`AC-W41-001`). |
| W42 | Compute Budget | FR-W42-001, FR-W42-002, FR-W42-003 | AC-W42-001 | Integration Test (`AC-W42-001`), Unit Test (budget threshold evaluation). |

---

## 14. Open Decisions & Proposed Values

### 14.1 Unresolved Open Decisions (`OPEN DECISION`)

| Topic | Affected Features | Status / Notes |
|---|---|---|
| Final tile size (`16×16` vs. `32×32` px) & map format | `W33`, `W34`, `W35`, `W16` | Requires prototype validation (`Section 9.2`, `Section 15`) |
| Final pixel palette, visual identity & sprite/animation standard | `W33`, `W34` | Requires art prototype (`Section 15`) |
| Final Overworld scale, procedural params & persistence granularity | `W6`, `W10`, `W4`, `W5` | Seed + deltas vs. chunk snapshots (`Section 15`) |
| Final biome unlock level balancing | `W1`, `W30` | Lv 1–15 table is initial proposal (`Section 8.1`) |
| NPC behavior & schedule complexity | `W11` | Requires gameplay scoping (`Section 15`) |
| Sandboxing / process isolation mechanism in single-container MVP | `I5`, `D3`, `D8`, `L1` | OS namespaces/seccomp, WASM, or worker sidecar (`Section 12.2`) |
| Authentication mechanism & Local-mode default auth | `I8`, `H10` | Session cookie vs. JWT vs. API token; localhost default (`Section 12.1`) |
| Secret encryption/key-management mechanism | `I4`, `M9` | Local OS keychain vs. encrypted store/env master key (`Section 12.3`) |
| WhatsApp transport/bridge mechanism | `H7` | Official Cloud API vs. local bridge |
| Browser automation engine & Docker bundling | `D6` | WebDriver/CDP sidecar vs. optional external |
| Plugin trust, signing & ABI packaging policy | `L1`, `L7` | Out-of-process RPC vs. WASM vs. Rust crate (`Section 15`) |
| Provider/model configuration UX | `A6`, `L2` | Beginner vs. advanced routing controls (`Section 15`) |
| Performance budgets (FPS, RAM, entity caps, WS rate, timeouts, size caps) | `A1`, `D2`–`D5`, `J1`, `J4`, `J7`, `K4`, `W13`, `W38` | Target values require prototype benchmarking (`Section 10.3`, `Section 15`) |
| Update, migration compatibility & Craftoria software license | `M9`, `L5` | Requires product/legal decision (`Section 15`) |

### 14.2 Provisional Engineering Proposals (`PROPOSED`)

- Serialized/queued SQLite WAL writer in Tokio to prevent `SQLITE_BUSY` contention under `E2` parallel execution.
- Direct `/dashboard` route with lazy PixiJS initialization so low-end devices and dashboard-only workflows avoid unnecessary rendering overhead.
- SQLite FTS5 keyword/BM25 search for `B5` Memory Search and `C4` Skill Discovery in MVP (avoiding heavyweight vector DB dependencies).
- Preset permission profiles (`Read-Only`, `Standard`, `Full-Supervised`) for `I1`.
- Unified diff format for `G3` Patch Management and versioned JSON/ZIP for `L6` Import/Export.
- Pausing environmental survival decay (`W31`) when World View is closed or user is in Control Dashboard.

---

## 15. Completeness & Consistency Audit

### 15.1 Inventory & Specification Completeness Audit

| Audit Check | Expected | Verified | Result |
|---|---:|---:|---|
| Agent Features (`A1`–`M9`) | 111 | 111 | Passed |
| World Features (`W1`–`W42`) | 42 | 42 | Passed |
| Total Features | 153 | 153 | Passed |
| Features with all 16 required subsections | 153 | 153 | Passed |
| Total Functional Requirements (`FR-*`) | >= 153 | 333 | Passed |
| Total Acceptance Criteria (`AC-*`) | >= 153 | 185 | Passed |
| Traceability Matrix rows | 153 | 153 | Passed |
| Mapped Verification Method entries | >= 153 | 246 | Passed |

*Note:* This audit verifies **documentation completeness and requirement traceability**. Actual software tests have not yet been executed because implementation has not started.

### 15.2 Source-Document Consistency Findings

1. **Feature Categorization Alignment:** [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md) (`Section 3.1–3.2`) lists the 9 additional agent features without a category letter and organizes the 42 world features into 10 groupings, whereas [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md) organizes them into `M1`–`M9` and World `A`–`F` (`W1`–`W42`). Both preserve the exact `111 + 42 = 153` scope.
2. **Single-User Scope vs. `users` Entity:** The single-user/private product scope (no multiplayer or PvP) is reconciled with `users` (`Section 5.2`) and `I8` Authentication (`Section 12.1`) by treating authentication as owner/device protection for self-hosted/local instances.
3. **Roadmap Security Ordering (`Section 11`):** Because Phase 2 introduces `A3` Tool Calling while Phase 5 lists *Security expansion*, baseline `I1`–`I4` and `I6` requirements are specified as hard dependencies for Phase 2 tool execution to uphold *Default deny* (`Section 6.1`).
4. **World Persistence Open Decision vs. SQLite Entities:** `Section 15` lists world persistence strategy as open while `Section 5.2`, `Section 10.2`, and `Phase 3` require persistent world state/pins. Documented as confirmed persistence with `OPEN DECISION` scoped to persistence granularity (seed + deltas vs. chunk snapshots).
