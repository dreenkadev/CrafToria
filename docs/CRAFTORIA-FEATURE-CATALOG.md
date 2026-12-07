# CRAFTORIA — COMPLETE FEATURE CATALOG

## 1. Document Metadata

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria Complete Feature Catalog |
| **Status** | Master Feature Specification (Draft v0.1) |
| **Date** | 26 November 2026 |
| **Companion Reference** | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md) |
| **Scope** | 111 Agent Features (A–M) + 42 World Features (W1–W42) = 153 Total Features |

---

## 2. Introduction

This document is the complete, authoritative inventory and functional specification of all **153 Craftoria features** (**111 Agent Features** and **42 World Features**). It expands the high-level inventory referenced in [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md) so that architects, backend/frontend engineers, AI agents, and contributors share an unambiguous understanding of what each feature means, why it exists, how it behaves, how it interacts with other components, and what constraints govern it.

Where technical implementation details are not yet finalized in the master reference, they are explicitly labeled:
- `OPEN DECISION` — Unresolved product or technical choice requiring validation or prototype testing.
- `PROPOSED` — Reasonable architectural or behavioral proposal awaiting formal approval.

---

## 3. Craftoria Product Context

Craftoria is an **AI Agent Platform** that represents agent activities through an interactive, cozy top-down 2D pixel-art world.

- **Core Product:** AI assistance, autonomous task execution, multi-agent orchestration, tool integration, memory, skills, and workflow automation.
- **Experience & Presentation Layer:** The 2D pixel-art world makes long-running or complex automation tangible, legible, and engaging without turning Craftoria into a standalone game.
- **Single-User / Private Scope:** Craftoria is designed as a single-user/private platform (no multiplayer or PvP). It supports both **Local** execution on a user's machine and **Self-Hosted Cloud** deployment on a private VPS via Docker Compose.
- **Technical Foundation:**
  - **Backend:** Rust modular monolith using Tokio (async runtime), Axum (HTTP API + WebSocket), Reqwest (HTTP client), Serde (serialization), SQLx + SQLite (persistence), `tracing` (observability), Clap (CLI), and TOML/Figment (configuration).
  - **Frontend:** Svelte 5 + TypeScript + PixiJS (2D renderer), providing World View, Quick Control Popup, and Control Dashboard.
  - **Integrations:** Local and cloud AI model providers (OpenAI, Anthropic, OpenAI-compatible, Ollama, custom adapters) and Model Context Protocol (MCP) servers.

---

## 4. Feature Classification & Design Principles

All 153 features are governed by Craftoria's non-negotiable architectural and product principles:

1. **Agent-First, World-Powered:** Agent execution is the core product; the world visualizes backend events.
2. **Single Source of Truth:** The Agent Runtime and SQLite backend own task execution state. World animations never determine task success or failure.
3. **Background Autonomy:** Agent tasks, scheduled jobs, and subagents continue executing even when the user closes World View or switches to the Control Dashboard.
4. **Independent Control Dashboard:** Every core agent capability must be operable from the Control Dashboard without entering World View.
5. **Non-Gating Progression:** Player XP, levels, quests, and biome unlocks belong to the Progression/World domains and must never lock or restrict core agent capabilities.
6. **Non-Blocking Survival:** Player HP, hunger, thirst, temperature, and combat affect only the world simulation and must never interrupt, pause, or damage real agent execution.
7. **Domain Separation:** Agent, World, Progression, and Presentation domains communicate through defined application services and event contracts without sharing primary ownership of the same data.
8. **Security by Default:** Default deny, least privilege, explicit approval for high-risk actions, workspace isolation, secret isolation, and no implicit trust in model outputs, skills, plugins, or MCP servers.
9. **Offline/Unconnected Resilience:** Craftoria must still open and remain usable (World View, local history, configuration, dashboard) when no AI provider connection is available.
10. **No UI-Only Completion:** No feature is considered `Done` based solely on UI mockups; backend logic, persistence, security, tests, and acceptance criteria must all pass.

---

# PART I — AGENT FEATURES (111)

## 5. Agent Features

### A. Agent Runtime & Intelligence

#### A1 — Autonomous Tool-Calling Loop

**Category:** Agent Runtime & Intelligence

**Definition:**
The core execution loop that allows an agent to iteratively reason about a goal, select and invoke tools, inspect tool outputs, update its working state, and repeat until the task is complete or human input is required.

**Purpose:**
Enables agents to perform real, multi-step autonomous work rather than acting as single-turn text generators.

**Expected Behavior:**
- **System:** Upon receiving a task, the Rust runtime transitions the task through `CREATED` -> `PLANNING` -> `RUNNING`, repeatedly calling the configured AI provider with current context and tool schemas, executing permitted tool calls, appending results, and checking termination/error/approval conditions.
- **User:** Submits a task via Chat, Dashboard, Quick Control, or Automation and observes live progress steps until completion, failure, or an approval/input prompt.

**System Relationship:**
Depends on `A2` (Multi-Step Reasoning), `A3` (Tool Calling), `A4` (Context Management), `D1` (Tool Registry), `I3` (Approval System), and `K7` (Persistent Task State). Emits events to `H4` (WebSocket) and the World Event Adapter.

**Important Constraints:**
- Must enforce bounded iteration/retry limits and respect `W42` (Compute Budget) and `I3` (Approval System) gates.
- Must persist state across steps so crashes or restarts do not lose progress (`K7`).
- Must never report a failed or timed-out loop as `COMPLETED`.

---

#### A2 — Multi-Step Reasoning

**Category:** Agent Runtime & Intelligence

**Definition:**
The capability of an agent to decompose a complex user request into ordered sub-steps, identify dependencies between steps, and determine an execution sequence before or during tool execution.

**Purpose:**
Prevents erratic or incomplete execution on non-trivial tasks that require planning, verification, and dependency ordering.

**Expected Behavior:**
- **System:** During `PLANNING` and `RUNNING`, the agent structures intermediate reasoning steps, tracks which prerequisites are satisfied, and adapts its plan when tool outputs reveal new information or errors.
- **User:** Receives structured progress updates and coherent outcomes on complex tasks (e.g., researching, editing multiple files, and running tests).

**System Relationship:**
Feeds directly into `A1` (Autonomous Tool-Calling Loop), `E1` (Subagent Delegation), and `M2` (Goal Management). Uses `A4` (Context Management) to retain plan state.

**Important Constraints:**
- Reasoning state must remain inspectable in `K9` (Debugging UI) and `K2` (Structured Logs) without exposing raw secrets (`I4`).

---

#### A3 — Tool Calling

**Category:** Agent Runtime & Intelligence

**Definition:**
The mechanism by which an agent invokes registered backend tools using structured arguments validated against tool schemas to perform real operations.

**Purpose:**
Bridges model intent and actual system actions (file edits, terminal commands, web fetches, MCP tools, custom tools).

**Expected Behavior:**
- **System:** Parses tool-call requests from model responses, validates arguments against `M7` (Tool Schema Discovery) / `D1` (Tool Registry), checks `D9` (Tool Permissions) and `I3` (Approval System), executes the tool, logs the call in `D11` (Execution Logs), and returns structured output or error details to the loop.
- **User:** Sees tool invocations and their outcomes in the task timeline (and optionally reflected in World View).

**System Relationship:**
Connects `A1` (Autonomous Tool-Calling Loop) with `D1`–`D11` (Tool & Integration System) and `I1`–`I3` (Permissions & Approvals).

**Important Constraints:**
- Invalid tool arguments must be caught before execution and returned as structured errors (`Section 4.3`).
- Tool calls must never bypass `I2` (Allow/Deny Tool Lists) or `I6` (Workspace Isolation).

---

#### A4 — Context Management

**Category:** Agent Runtime & Intelligence

**Definition:**
The runtime subsystem that assembles, orders, and budgets the prompt context sent to an AI model—combining system instructions, conversation history, active task state, relevant memories, loaded skills, and file references.

**Purpose:**
Ensures models receive accurate, relevant information within their token window without dropping critical constraints or task instructions.

**Expected Behavior:**
- **System:** Builds the model payload per turn, prioritizing active instructions, recent tool outputs, `B1`–`B4` (Memory), `C2` (Dynamic Loading of skills), and `G6` (File Context References) within the target model's context limit.
- **User:** Experiences consistent agent awareness of prior turns, referenced files, and project rules.

**System Relationship:**
Works with `A5` (Context Compaction), `A10` (Conversation History), `B1`–`B6` (Memory System), `C3` (Progressive Disclosure), and `G6` (File Context References).

**Important Constraints:**
- Must isolate context across sessions (`A9`) and subagents (`E3`).
- Must redact or exclude secrets (`I4`) and isolate untrusted external content (`I10`).

---

#### A5 — Context Compaction

**Category:** Agent Runtime & Intelligence

**Definition:**
The process of summarizing or compressing older conversation turns and tool outputs when approaching a model's context window limit while preserving key decisions, constraints, and task state.

**Purpose:**
Allows long-running tasks and extended sessions to continue without failing due to context overflow.

**Expected Behavior:**
- **System:** Monitors token usage against the active model's context limit. When a threshold is reached (`PROPOSED`: configurable threshold), older non-critical turns are summarized into a compact state block while preserving active task goals, recent tool results, and system/permission rules.
- **User:** Can continue long sessions seamlessly and optionally trigger or inspect compaction status.

**System Relationship:**
Triggered by `A4` (Context Management); coordinates with `A10` (Conversation History) and `B4` (Session Memory) so raw history remains persisted even after prompt compaction.

**Important Constraints:**
- Compaction must never discard active permission constraints, approval requirements, or unpersisted task state.
- Original uncompacted messages must remain preserved in `A10` (Conversation History).

---

#### A6 — Provider Router

**Category:** Agent Runtime & Intelligence

**Definition:**
A backend routing layer that selects the appropriate AI provider and model for a request based on user configuration, model capabilities (e.g., tool calling, vision), availability, cost, or routing policies.

**Purpose:**
Decouples agent tasks from any single AI vendor and supports hybrid local (e.g., Ollama) and cloud (OpenAI, Anthropic, OpenAI-compatible) setups.

**Expected Behavior:**
- **System:** Evaluates request requirements (such as multimodal vision `J2` or tool calling `A3`) against configured providers (`L2`), selects the best eligible provider/model, and dispatches the request via `Reqwest`.
- **User:** Configures preferred providers/models globally, per-agent, or per-task in Control Dashboard or Quick Control.

**System Relationship:**
Depends on `L2` (Provider Adapters & Custom Providers) and `L5` (Configuration System); feeds `A7` (Model Fallback) and `K5` (Token & Cost Tracking).

**Important Constraints:**
- Must not assume all providers support identical capabilities (e.g., streaming, vision, or native tool calling).
- `OPEN DECISION`: Exact UX and rule-precedence for model/provider selection (`Section 15`).

---

#### A7 — Model Fallback

**Category:** Agent Runtime & Intelligence

**Definition:**
An automatic resilience mechanism that switches to a configured secondary model or provider when the primary model fails, times out, hits rate limits, or is unavailable.

**Purpose:**
Improves reliability for autonomous and background tasks when external AI APIs experience outages or throttling.

**Expected Behavior:**
- **System:** On retryable provider failure (timeout, 429 rate limit, 5xx), checks configured fallback rules; if an eligible fallback model satisfies required task capabilities, retries with the fallback and logs the switch.
- **User:** Sees uninterrupted task completion (with transparent provider/model indicator in logs/UI) or a clear failure if all fallbacks are exhausted.

**System Relationship:**
Operates with `A6` (Provider Router), `F8` (Retry Mechanism), `K3` (Error Tracking), and `K5` (Token & Cost Tracking).

**Important Constraints:**
- Must respect capability compatibility (e.g., do not fall back to a text-only model for a required vision step).
- Must enforce bounded retry/fallback limits (`Section 4.3`).

---

#### A8 — Response Streaming

**Category:** Agent Runtime & Intelligence

**Definition:**
Progressive delivery of model output tokens, reasoning updates, and tool-call status from the provider through the Rust backend to connected clients in real time.

**Purpose:**
Provides responsive feedback during long generations instead of blocking until completion.

**Expected Behavior:**
- **System:** Consumes streaming chunks from provider adapters (`L2`) and pushes incremental events over `H4` (WebSocket) to `H1` (Web UI) and `H2` (Chat Interface).
- **User:** Sees responses appear token-by-token and can intervene early via `M4` (Session Steering) if the agent heads in the wrong direction.

**System Relationship:**
Connects `L2` (Provider Adapters) to `H3` (Centralized Gateway), `H4` (WebSocket), and `H2` (Chat Interface).

**Important Constraints:**
- Final persisted message state (`A10`) must be committed cleanly even if a client disconnects mid-stream.
- Must degrade gracefully if a specific provider adapter does not support streaming.

---

#### A9 — Session Management

**Category:** Agent Runtime & Intelligence

**Definition:**
Management of independent agent conversation and execution sessions, including each session's unique ID, lifecycle state, active agent/model binding, workspace association, and configuration.

**Purpose:**
Allows users to run multiple distinct lines of work concurrently or sequentially without mixing contexts.

**Expected Behavior:**
- **System:** Creates, loads, pauses, resumes, archives, and deletes sessions in SQLite (`sessions` entity), isolating each session's message stream and runtime state.
- **User:** Switches between active or past sessions in the Dashboard or Chat Interface, or interacts across channels (`H9`).

**System Relationship:**
Foundational to `A10` (Conversation History), `B4` (Session Memory), `H9` (Multi-Channel Sessions), and `M4` (Session Steering).

**Important Constraints:**
- Session state must survive backend restarts.
- Sessions must remain isolated unless explicitly referenced.

---

#### A10 — Conversation History

**Category:** Agent Runtime & Intelligence

**Definition:**
Persistent storage and retrieval of all user messages, assistant responses, tool-call records, and system notices belonging to a session.

**Purpose:**
Enables auditability, resuming earlier work, and reviewing how an agent arrived at a result.

**Expected Behavior:**
- **System:** Persists every message (`messages` entity) with timestamps and correlation metadata in SQLite, supporting paginated retrieval and search.
- **User:** Scrolls through past conversations, inspects historical tool calls, and resumes older sessions even when offline or without an active AI provider (`Section 1.2 #10`).

**System Relationship:**
Owned by `A9` (Session Management); read by `A4` (Context Management), `K9` (Debugging UI), and `M8` (Data Export).

**Important Constraints:**
- Stored history must redact secrets (`I4`) before persistence or display.

---

### B. Memory System

#### B1 — Persistent Memory

**Category:** Memory System

**Definition:**
Long-term storage of distilled facts, preferences, and knowledge in SQLite (`memories` entity) that persists across sessions and application restarts.

**Purpose:**
Prevents users from having to repeatedly re-explain recurring context, preferences, or project conventions.

**Expected Behavior:**
- **System:** Writes validated memory entries with scope tags (user, project, agent), timestamps, and provenance, and retrieves them during `A4` (Context Management).
- **User:** Benefits from continuity across sessions and can inspect or manage stored memories in the Control Dashboard.

**System Relationship:**
Parent capability for `B2` (User Memory), `B3` (Project Memory), `B5` (Memory Search), and `B6` (Memory Curation, Update & Isolation).

**Important Constraints:**
- Must never store unredacted credentials or secrets (`I4`).
- Must survive backend restarts and be included in `M9` (Backup & Restore).

---

#### B2 — User Memory

**Category:** Memory System

**Definition:**
Persistent memory scoped to the user's personal preferences, communication style, recurring instructions, and general working context.

**Purpose:**
Tailors agent behavior to the user's preferred workflows across all projects.

**Expected Behavior:**
- **System:** Stores user-level preferences (e.g., preferred language, coding style, output format) and injects relevant entries into compatible sessions.
- **User:** Sets or updates personal preferences explicitly or via agent interaction, and can view/edit them in the Dashboard.

**System Relationship:**
Specializes `B1` (Persistent Memory); managed via `B6` (Memory Curation, Update & Isolation) and consumed by `A4` (Context Management).

**Important Constraints:**
- Must not override explicit security policies (`I1`–`I3`) or project-specific constraints where project rules take precedence.

---

#### B3 — Project Memory

**Category:** Memory System

**Definition:**
Persistent memory scoped to a specific workspace or project, capturing architecture decisions, codebase conventions, build/test commands, and domain knowledge.

**Purpose:**
Keeps agents aligned with project-specific rules and history without polluting unrelated projects.

**Expected Behavior:**
- **System:** Associates memory records with a `workspace_id` (`G1`) and loads them only when operating within that workspace.
- **User:** Works across multiple projects where each project's agents retain accurate project-specific context.

**System Relationship:**
Tied to `G1` (Workspace Management) and `I6` (Workspace Isolation); queried via `B5` (Memory Search).

**Important Constraints:**
- Strictly isolated per workspace (`B6`, `I6`); project memory from Workspace A must never leak into Workspace B.

---

#### B4 — Session Memory

**Category:** Memory System

**Definition:**
Ephemeral or session-scoped working memory that tracks intermediate findings, temporary notes, and current task state for a single session.

**Purpose:**
Supports multi-step reasoning and compaction within a session without cluttering permanent user or project memory.

**Expected Behavior:**
- **System:** Maintains scratch/working state tied to `session_id` (`A9`); cleared or archived when the session ends unless explicitly promoted to `B2` or `B3`.
- **User:** Sees agents remember details discovered earlier in the same task even after `A5` (Context Compaction).

**System Relationship:**
Supports `A4` (Context Management), `A5` (Context Compaction), and `A9` (Session Management).

**Important Constraints:**
- Must not automatically promote unverified or untrusted external content into permanent memory (`I10`).

---

#### B5 — Memory Search

**Category:** Memory System

**Definition:**
Query and retrieval capability for locating relevant memories by keyword, scope, tags, recency, or relevance (`PROPOSED`: full-text and/or semantic indexing in SQLite).

**Purpose:**
Allows agents and users to retrieve only pertinent memories rather than stuffing the entire memory store into every prompt.

**Expected Behavior:**
- **System:** Executes scoped queries against `memories` filtered by active user, workspace, and agent permissions, returning ranked results.
- **User:** Searches memories in the Control Dashboard; agents query memories autonomously when context requires historical knowledge.

**System Relationship:**
Queries `B1`–`B4`; feeds `A4` (Context Management) and `H1` (Web UI / Control Dashboard).

**Important Constraints:**
- Search results must strictly obey `B6` (Memory Isolation) boundaries.

---

#### B6 — Memory Curation, Update & Isolation

**Category:** Memory System

**Definition:**
Lifecycle controls for reviewing, editing, deduplicating, expiring, deleting, and strictly isolating memory records across scopes (user, project, agent, session).

**Purpose:**
Prevents memory rot, stale instructions, contradictions, and cross-context data leakage.

**Expected Behavior:**
- **System:** Enforces scope predicates on every read/write, supports updating or superseding outdated memories, and prevents subagents or unrelated workspaces from accessing restricted memory scopes.
- **User:** Inspects, edits, or deletes stored memories in the Control Dashboard.

**System Relationship:**
Governs `B1`–`B5` and enforces `E3` (Agent Isolation) and `I6` (Workspace Isolation).

**Important Constraints:**
- Memory belonging to one project, agent, or session must never leak into unrelated contexts.

---

### C. Skills System

#### C1 — SKILL.md Standard

**Category:** Skills System

**Definition:**
A standardized Markdown-based skill definition format (`SKILL.md`) containing structured metadata (name, description, triggers, requirements, permissions) and instructional content.

**Purpose:**
Provides a portable, human-readable, and machine-parseable contract for packaging reusable agent capabilities and workflows.

**Expected Behavior:**
- **System:** Parses `SKILL.md` frontmatter/metadata and body instructions into the `skills` registry (`Section 5.2`).
- **User:** Reads, authors, or imports skills using a consistent format across Craftoria.

**System Relationship:**
Foundation for `C2`–`C6` and `M1` (Self-Learning Skills).

**Important Constraints:**
- Format parsing must reject malformed or unvalidated skills (`C6`).

---

#### C2 — Dynamic Loading

**Category:** Skills System

**Definition:**
On-demand loading of a skill's full instructions and supporting resources only when a task requires it, rather than preloading all skills at startup.

**Purpose:**
Conserves model context window tokens, reduces latency, and avoids confusing the model with irrelevant instructions.

**Expected Behavior:**
- **System:** Matches task intent against lightweight skill metadata (`C3`); loads the full `SKILL.md` and referenced scripts/resources into `A4` (Context Management) only when selected.
- **User:** Can maintain a large library of skills without degrading baseline agent performance.

**System Relationship:**
Works closely with `C3` (Progressive Disclosure), `C4` (Skill Discovery), and `A4` (Context Management).

**Important Constraints:**
- Dynamic loading must only load validated (`C6`) and enabled (`C5`) skills.

---

#### C3 — Progressive Disclosure

**Category:** Skills System

**Definition:**
A staged exposure pattern where the agent initially sees only concise skill metadata (name + short description) and receives full instructions, examples, or reference files only after invoking/selecting the skill.

**Purpose:**
Maximizes the number of discoverable skills while keeping prompt overhead minimal.

**Expected Behavior:**
- **System:** Injects a compact skill index into context; upon skill selection, reveals full `SKILL.md` instructions and any auxiliary files.
- **User:** Gains broad skill coverage without hitting context limits early.

**System Relationship:**
Paired with `C2` (Dynamic Loading) and `C4` (Skill Discovery).

**Important Constraints:**
- Must not bypass `C6` (Skill Validation) or permission checks when escalating from metadata to full execution.

---

#### C4 — Skill Discovery

**Category:** Skills System

**Definition:**
The mechanism by which agents and users search, filter, and match available skills based on descriptions, capabilities, tags, and task requirements.

**Purpose:**
Ensures the right skill is found and applied automatically or manually when relevant.

**Expected Behavior:**
- **System:** Indexes enabled skills from the `skills` registry and surfaces matching candidates to the agent during `PLANNING`/`RUNNING` or to the user in the Dashboard.
- **User:** Browses, searches, and assigns skills to agents or tasks.

**System Relationship:**
Reads from `C1` (`SKILL.md` Standard) and `C5` (Skill Installation & Management); feeds `C2` (Dynamic Loading).

**Important Constraints:**
- Disabled or unvalidated skills must not be auto-activated for execution.

---

#### C5 — Skill Installation, Management & Custom Skills

**Category:** Skills System

**Definition:**
User-facing and CLI workflows to install, enable, disable, update, inspect, remove, and author custom skills.

**Purpose:**
Gives users full control over their agent's specialized capabilities and lets them encode their own domain workflows.

**Expected Behavior:**
- **System:** Manages skill lifecycle states in SQLite and filesystem storage, tracks user-managed skills for `M9` (Backup & Restore), and enforces `C6` (Skill Validation) on install/update.
- **User:** Installs, toggles, edits, or creates custom skills via the Control Dashboard (`Section 7.3`) or CLI (`L4`).

**System Relationship:**
Interacts with `C1` (`SKILL.md`), `C6` (Skill Validation), `I1` (Permission Profiles), `L6` (Import & Export), and `M9` (Backup & Restore).

**Important Constraints:**
- Installing a skill must **never** automatically grant it trust or elevated permissions (`Section 6.3`).

---

#### C6 — Skill Validation

**Category:** Skills System

**Definition:**
Automated verification of a skill's structure, `SKILL.md` metadata, declared dependencies, required tools, and requested permissions before activation.

**Purpose:**
Protects the platform against broken, incompatible, or malicious skills (`Section 6.3`).

**Expected Behavior:**
- **System:** Validates schema completeness, checks referenced tools/dependencies against `D1` (Tool Registry), flags high-risk permission requests for `I3` (Approval System), and blocks invalid skills from activation.
- **User:** Sees clear validation errors or permission warnings before enabling a skill.

**System Relationship:**
Required gate for `C5` (Skill Management), `M1` (Self-Learning Skills), and `I3` (Approval System).

**Important Constraints:**
- Must enforce `Section 6.1` (*Default deny*): unvalidated skills cannot execute.

---

### D. Tool & Integration System

#### D1 — Tool Registry

**Category:** Tool & Integration System

**Definition:**
A centralized backend registry (`tool_registry` entity) storing all built-in, custom, and MCP-provided tool definitions, JSON schemas, risk classifications, availability status, and configuration.

**Purpose:**
Provides a single, authoritative catalog of capabilities so agents, permissions, and the UI stay synchronized.

**Expected Behavior:**
- **System:** Registers tools at startup or dynamically (for `D7` MCP / `D8` Custom Tools / `L1` Plugins), validates schemas, and exposes eligible tools per agent permission profile.
- **User:** Views, enables/disables, and configures tool permissions in the Control Dashboard (`Section 7.3`).

**System Relationship:**
Central hub for `A3` (Tool Calling), `D2`–`D11`, `I2` (Allow/Deny Tool Lists), and `M7` (Tool Schema Discovery).

**Important Constraints:**
- Tools cannot be invoked unless registered and permitted under `D9` / `I1`–`I3`.

---

#### D2 — Filesystem Tools

**Category:** Tool & Integration System

**Definition:**
Built-in tools enabling agents to list directories, read files, create files, edit content, search text, move, and delete files within permitted paths.

**Purpose:**
Allows agents to perform real software engineering, documentation, and data-management work on local or workspace files.

**Expected Behavior:**
- **System:** Executes filesystem operations via the Rust backend after canonicalizing paths and verifying `I6` (Workspace Isolation) and `D9` (Tool Permissions). Destructive operations (e.g., delete/overwrite outside safe rules) trigger `I3` (Approval System).
- **User:** Sees file changes reflected in their workspace and tracked in `D11` (Execution Logs) / `G7` (Automatic Checkpoint).

**System Relationship:**
Directly supports `G2` (File Read, Write & Edit), `G3` (Patch Management), `I6` (Workspace Isolation), and `I3` (Approval System).

**Important Constraints:**
- Must block path traversal (`../`, symlinks escaping workspace) and unauthorized filesystem access (`Section 6.3`).

---

#### D3 — Terminal Tools

**Category:** Tool & Integration System

**Definition:**
Built-in tools allowing agents to execute permitted shell or terminal commands in a controlled environment.

**Purpose:**
Enables running builds, tests, linters, scripts, package managers, and CLI utilities required by real-world tasks.

**Expected Behavior:**
- **System:** Evaluates command against command policy (`Section 6.3`), risk tier (`Section 4.4`), and `I5` (Sandbox Execution); captures stdout, stderr, exit code, and duration, logging everything to `D11`.
- **User:** Approves high-risk commands when prompted and inspects live or completed command output in the Dashboard/Chat.

**System Relationship:**
Pairs with `D4` (Process Management), `I3` (Approval System), `I5` (Sandbox Execution), and `D11` (Execution Logs).

**Important Constraints:**
- Dangerous commands must require explicit approval or be rejected (`Prohibited` tier, `Section 4.4`).
- Must enforce timeouts and resource limits so hung commands do not stall the runtime.

---

#### D4 — Process Management

**Category:** Tool & Integration System

**Definition:**
Backend capability to spawn, track, inspect output from, send input to, and terminate background or long-running OS processes initiated by agents.

**Purpose:**
Prevents orphaned child processes and lets agents and users manage dev servers, test runners, or build jobs safely.

**Expected Behavior:**
- **System:** Tracks process PIDs/handles in Tokio, streams or buffers logs, enforces workspace/sandbox boundaries, and cleans up child processes on cancellation or shutdown.
- **User:** Views running processes, checks their output, or terminates them from the Control Dashboard or Session Steering (`M4`).

**System Relationship:**
Supports `D3` (Terminal Tools), `F3` (Background Tasks), `I5` (Sandbox Execution), and `M4` (Session Steering).

**Important Constraints:**
- Must respect `I5` (Sandbox Execution / Process Isolation) and terminate runaway processes cleanly.

---

#### D5 — Web Search & Fetch

**Category:** Tool & Integration System

**Definition:**
Tools that allow agents to query search engines or fetch and parse webpage content over HTTP/HTTPS.

**Purpose:**
Enables agents to gather up-to-date documentation, research, and external references without manual user copy-pasting.

**Expected Behavior:**
- **System:** Uses `Reqwest` with configured timeouts, size caps, and URL/network policies to retrieve search results or page content, sanitizing/isolating fetched text before injecting it into context.
- **User:** Reviews cited URLs and fetched summaries in agent responses and logs.

**System Relationship:**
Works with `I10` (Prompt-Injection Defense), `D9` (Tool Permissions), and `D11` (Execution Logs).

**Important Constraints:**
- Fetched web content is **untrusted** and must be isolated against prompt injection (`I10`, `Section 6.1 #8`).
- Must not bypass network/SSRF restrictions (`PROPOSED`: block private/loopback ranges unless explicitly allowed).

---

#### D6 — Browser Automation

**Category:** Tool & Integration System

**Definition:**
Tooling that enables an agent to control a browser session—navigating URLs, clicking elements, typing into forms, taking screenshots, and extracting DOM/page state.

**Purpose:**
Supports tasks involving interactive web apps, testing web UIs, or workflows where static HTTP fetch (`D5`) is insufficient.

**Expected Behavior:**
- **System:** Launches or connects to an isolated browser automation driver under `D9` (Tool Permissions), executes scripted actions, and returns DOM snapshots or screenshots (usable by `J2` Vision).
- **User:** Monitors browser actions, approves sensitive form submissions/logins (`I3`), and inspects captured screenshots/artifacts (`G5`).

**System Relationship:**
Interacts with `D5` (Web Search & Fetch), `J2` (Vision), `I3` (Approval System), and `I10` (Prompt-Injection Defense).

**Important Constraints:**
- Web page content is untrusted (`I10`); credential entry or destructive web actions require explicit approval (`I3`) and secret protection (`I4`).

---

#### D7 — MCP Integration

**Category:** Tool & Integration System

**Definition:**
Support for connecting to Model Context Protocol (MCP) servers so Craftoria agents can discover and invoke external tools, resources, and prompts via a standardized protocol.

**Purpose:**
Makes Craftoria interoperable with the broader MCP ecosystem without writing bespoke Rust adapters for every external service.

**Expected Behavior:**
- **System:** Connects to configured local or remote MCP servers, discovers their tool schemas into `D1` (Tool Registry), enforces `D9` / `I2` / `I3` permission and approval rules on every call, and logs invocations to `D11`.
- **User:** Adds, enables, configures, and revokes MCP servers in the Control Dashboard (`Section 7.3`).

**System Relationship:**
Feeds `D1` (Tool Registry), `D10` (Tool Discovery), `M7` (Tool Schema Discovery), and `I1`–`I3` (Security & Permissions).

**Important Constraints:**
- MCP servers are **never automatically trusted** upon installation (`Section 6.3`).
- Tool outputs from MCP servers are subject to `I10` (Prompt-Injection Defense) and `I4` (Secret Isolation).

---

#### D8 — Custom Tools

**Category:** Tool & Integration System

**Definition:**
Capability for users and developers to define, register, configure, and invoke custom tools tailored to their local environment or workflows.

**Purpose:**
Allows extending Craftoria's action space beyond built-in tools and third-party MCP servers.

**Expected Behavior:**
- **System:** Loads custom tool definitions (schema, handler/command, risk tier, permissions) into `D1` (Tool Registry), validates inputs at call time, and enforces `D9` and `I5`.
- **User:** Registers custom tools via configuration (`L5`), Dashboard, or Extension SDK (`L7`).

**System Relationship:**
Integrates with `D1` (Tool Registry), `D9` (Tool Permissions), `L1` (Plugin System), and `L7` (Extension SDK).

**Important Constraints:**
- Custom tools must not be trusted implicitly (`Section 6.3`); they must declare risk levels and obey sandbox/workspace boundaries.

---

#### D9 — Tool Permissions

**Category:** Tool & Integration System

**Definition:**
Fine-grained access control governing which tools an agent or subagent may see and execute, and under what constraints (e.g., read-only vs. write, path scopes, risk tiers).

**Purpose:**
Enforces least privilege (`Section 6.1 #2`) so agents cannot perform unauthorized actions.

**Expected Behavior:**
- **System:** Evaluates `I1` (Permission Profiles) and `I2` (Allow/Deny Tool Lists) before exposing tools to the model and again before executing any tool call (`A3`).
- **User:** Configures tool permissions per agent, role, or workspace in the Control Dashboard.

**System Relationship:**
Enforced at `D1` (Tool Registry) and `A3` (Tool Calling); backed by `I1`, `I2`, `I3`, and `I9` (Authorization).

**Important Constraints:**
- Default-deny posture (`Section 6.1 #1`): unpermitted tools are hidden and rejected.

---

#### D10 — Tool Discovery

**Category:** Tool & Integration System

**Definition:**
The runtime mechanism allowing an agent to search or filter available, permitted tools by name, category, or capability before invoking them.

**Purpose:**
Prevents context bloat when many built-in, MCP, and custom tools are registered, helping the agent pick the right tool accurately.

**Expected Behavior:**
- **System:** Queries `D1` (Tool Registry) filtered by `D9` (Tool Permissions) and surfaces matching tools and their schemas (`M7`) to the agent.
- **User:** Indirectly benefits from higher tool-selection accuracy and lower token usage.

**System Relationship:**
Reads `D1` (Tool Registry) and `D9` (Tool Permissions); pairs with `M7` (Tool Schema Discovery).

**Important Constraints:**
- Discovery must never reveal tools denied by `D9` or `I2`.

---

#### D11 — Execution Logs

**Category:** Tool & Integration System

**Definition:**
Persistent records (`tool_executions` entity) capturing every tool invocation's ID, agent/task/session ID, input arguments, output/error, duration, approval status, and timestamp.

**Purpose:**
Provides full transparency, debugging capability, and security auditability for all agent actions.

**Expected Behavior:**
- **System:** Writes an immutable execution record to SQLite for every tool attempt (including denied or failed calls), redacting sensitive values (`I4`).
- **User:** Inspects tool call inputs, outputs, and errors in the Control Dashboard (`Section 7.3`) and `K9` (Debugging UI).

**System Relationship:**
Consumed by `K2` (Structured Logs), `K9` (Debugging UI), `I7` (Audit Logs), and `M8` (Data Export).

**Important Constraints:**
- Secrets must be redacted before storage (`I4`).

---

### E. Multi-Agent System

#### E1 — Subagent Delegation

**Category:** Multi-Agent System

**Definition:**
The ability of a Main Agent to spawn or assign focused sub-tasks to specialized subagents (`subagent_runs` entity) rather than executing all steps in a single context.

**Purpose:**
Improves modularity, context hygiene, specialization, and throughput on complex tasks (`Section 4.1`).

**Expected Behavior:**
- **System:** Main Agent creates a subagent run with a defined role (`E4`), isolated context (`E3`), workspace scope (`I6`), and permission profile (`I1`), then monitors its execution state until completion or failure.
- **User:** Sees delegated subagents in the Dashboard task tree and optionally as `W13` (Subagent) entities in World View.

**System Relationship:**
Core of `E2`–`E9`; connects to `A1` (Autonomous Tool-Calling Loop) and World Event Adapter (`W13`).

**Important Constraints:**
- A subagent must **never** escalate privileges beyond its parent's or assigned profile's permissions (`Section 10.2`).

---

#### E2 — Parallel Execution

**Category:** Multi-Agent System

**Definition:**
Concurrent execution of multiple independent tasks or subagents using Tokio's async runtime.

**Purpose:**
Reduces wall-clock completion time for multi-part research, batch operations, or multi-module workflows.

**Expected Behavior:**
- **System:** Schedules eligible independent subagents or `M5` (Batch Execution) items concurrently, respecting provider rate limits, `W42` (Compute Budget), and SQLite write serialization (`PROPOSED`: bounded concurrency limits).
- **User:** Observes multiple subagents/workers running simultaneously in Dashboard and World View.

**System Relationship:**
Used by `E1` (Subagent Delegation), `M5` (Batch Execution), and `M6` (Workflow Pipelines).

**Important Constraints:**
- Concurrent agents operating on shared files must respect workspace/file locking or isolation rules (`E3`, `I6`) to avoid race conditions.

---

#### E3 — Agent Isolation

**Category:** Multi-Agent System

**Definition:**
Strict separation of each agent's and subagent's prompt context, session memory, permission profile, workspace scope, and execution state.

**Purpose:**
Prevents context contamination, accidental cross-task interference, and privilege escalation between agents.

**Expected Behavior:**
- **System:** Instantiates each subagent with its own context window (`A4`), scoped memory (`B6`), and explicit workspace/tool boundaries (`I1`, `I6`).
- **User:** Relies on predictable, contained subagent behavior even when multiple agents run concurrently.

**System Relationship:**
Enforces `B6` (Memory Isolation), `D9` (Tool Permissions), `I1` (Permission Profiles), and `I6` (Workspace Isolation).

**Important Constraints:**
- Subagents cannot read unrelated sessions, memories, or workspaces outside their granted scope.

---

#### E4 — Agent Roles

**Category:** Multi-Agent System

**Definition:**
Reusable role definitions (`agent_roles` entity) specifying an agent's responsibilities, system instructions, default model/provider preferences, allowed tools, and permission profile (e.g., Researcher, Developer, Tester, Reviewer).

**Purpose:**
Standardizes specialized agent behavior and makes multi-agent delegation predictable and configurable.

**Expected Behavior:**
- **System:** Applies the selected role template when instantiating an agent or subagent (`E1`).
- **User:** Selects built-in roles or creates custom roles in the Control Dashboard.

**System Relationship:**
Stored in `E5` (Agent Registry); used by `E1` (Subagent Delegation) and `I1` (Permission Profiles).

**Important Constraints:**
- Role definitions cannot grant `Prohibited` operations or bypass `I3` (Approval System).

---

#### E5 — Agent Registry

**Category:** Multi-Agent System

**Definition:**
A centralized registry (`agents` and `agent_roles` entities) tracking all configured agents, their identities, roles, capabilities, models, permission profiles, and current runtime status.

**Purpose:**
Gives the orchestrator and user a single place to discover, configure, and monitor available agents.

**Expected Behavior:**
- **System:** Maintains persistent agent configurations and live status (`idle`, `running`, `paused`, `waiting`, `failed`) in SQLite and memory.
- **User:** Creates, edits, enables/disables, and inspects agents in the Control Dashboard (`Section 7.3`).

**System Relationship:**
Read by `E1` (Subagent Delegation), `A6` (Provider Router), and `H1` (Web UI / Control Dashboard).

**Important Constraints:**
- Deleting or disabling an agent must handle any active tasks gracefully without corrupting task history.

---

#### E6 — Agent Communication

**Category:** Multi-Agent System

**Definition:**
Structured, backend-mediated message passing between parent agents, subagents, and workflow steps for task briefs, status updates, clarification requests, and result payloads.

**Purpose:**
Coordinates multi-agent collaboration without exposing raw, unstructured shared state.

**Expected Behavior:**
- **System:** Routes typed messages/events with `correlation_id` and `causation_id` (`Section 5.4`) through the backend bus, persisting key exchanges for traceability.
- **User:** Inspects inter-agent delegation briefs and returned reports in the Dashboard / Debugging UI (`K9`).

**System Relationship:**
Supports `E1` (Subagent Delegation), `E8` (Result Aggregation), and `E9` (Parent-Child Tracking).

**Important Constraints:**
- Inter-agent messages must not bypass `I10` (Prompt-Injection Defense) if a subagent processed untrusted external data.

---

#### E7 — Agent Lifecycle

**Category:** Multi-Agent System

**Definition:**
Explicit state machine managing an agent/subagent instance from creation and initialization through execution, pausing, waiting for input/approval, completion, failure, and termination.

**Purpose:**
Ensures clean resource management, predictable cancellation, and reliable recovery across restarts.

**Expected Behavior:**
- **System:** Transitions agent runs through defined states (`Section 4.2`), emits lifecycle events (`Section 5.4`), and cleans up child processes (`D4`) upon termination or cancellation.
- **User:** Starts, pauses, resumes, or cancels agent runs from Quick Control or Dashboard.

**System Relationship:**
Aligned with `K7` (Persistent Task State), `F9` (Pause & Resume), and `M4` (Session Steering).

**Important Constraints:**
- Terminated/failed subagents must release resources and report accurate status to parent agents.

---

#### E8 — Result Aggregation

**Category:** Multi-Agent System

**Definition:**
The process by which a Main Agent collects, validates, reconciles, and synthesizes outputs from one or more subagents into a unified deliverable (`Section 4.1`).

**Purpose:**
Presents the user with a coherent final answer or artifact rather than fragmented subagent outputs.

**Expected Behavior:**
- **System:** Waits for delegated subagent runs (handling partial results or subagent failures per `Section 4.3`), verifies outputs against the parent goal, and produces the final task result and `G5` (Artifacts).
- **User:** Receives a consolidated summary and links to all generated artifacts, with drill-down access to individual subagent results.

**System Relationship:**
Completes `E1` (Subagent Delegation) and `E2` (Parallel Execution); interacts with `G5` (Artifact Management).

**Important Constraints:**
- If a critical subagent fails, the aggregator must surface the partial/failed state honestly and never fabricate success (`Section 4.2`).

---

#### E9 — Parent-Child Tracking

**Category:** Multi-Agent System

**Definition:**
Persistent lineage tracking linking every subagent run (`subagent_runs`) to its parent task, parent agent, and root correlation ID.

**Purpose:**
Enables hierarchical task visualization, cascading cancellation, cost attribution, and root-cause debugging.

**Expected Behavior:**
- **System:** Records `parent_task_id` / `parent_agent_id` and `causation_id` on spawn; supports querying the full execution tree and propagating cancellation when a parent task is aborted.
- **User:** Views parent-child agent trees in the Dashboard and `K9` (Debugging UI).

**System Relationship:**
Supports `E1` (Subagent Delegation), `K1` (Distributed Tracing), `K5` (Token & Cost Tracking), and `M4` (Session Steering).

**Important Constraints:**
- Must prevent unbounded recursive spawning (`PROPOSED`: configurable max delegation depth).

---

### F. Automation & Scheduling

#### F1 — Cron Jobs

**Category:** Automation & Scheduling

**Definition:**
Time-based scheduled jobs defined using standard cron expressions (`scheduled_jobs` entity) that trigger agent tasks or workflows automatically.

**Purpose:**
Automates recurring work such as daily summaries, repository checks, backups, or monitoring.

**Expected Behavior:**
- **System:** Evaluates cron schedules in the Tokio scheduler, enqueues tasks at due times, records run history, and persists next-run metadata in SQLite.
- **User:** Creates, edits, enables/disables, and inspects cron jobs in the Control Dashboard (`Section 7.3`).

**System Relationship:**
Built on `F2` (One-Time & Recurring Jobs), `F7` (Persistent Job State), and `A1` (Autonomous Tool-Calling Loop) / `M6` (Workflow Pipelines).

**Important Constraints:**
- Scheduled jobs must respect `I1`–`I3` (Permissions & Approvals); if a scheduled job hits a `High`-risk action requiring approval, it pauses in `AWAITING_APPROVAL` and notifies the user (`H8`).

---

#### F2 — One-Time & Recurring Jobs

**Category:** Automation & Scheduling

**Definition:**
Scheduling support for both single-execution delayed/at-time jobs and repeating interval/cron jobs.

**Purpose:**
Covers both ad-hoc deferred actions ("run this at 02:00") and ongoing schedules.

**Expected Behavior:**
- **System:** Tracks job type (`one_time` vs. `recurring`), marks one-time jobs complete after execution, and reschedules recurring jobs per policy.
- **User:** Schedules either one-off reminders/tasks or recurring automations from Chat, CLI, or Dashboard.

**System Relationship:**
Works with `F1` (Cron Jobs), `F7` (Persistent Job State), and `F9` (Pause & Resume).

**Important Constraints:**
- Missed schedules during downtime must follow an explicit misfire policy (`PROPOSED`: skip vs. run-once catch-up, configurable per job).

---

#### F3 — Background Tasks

**Category:** Automation & Scheduling

**Definition:**
Asynchronous execution of agent tasks and jobs in the Rust backend independent of active UI connections or World View visibility.

**Purpose:**
Satisfies `Section 1.2 #4`: users can submit work, close the browser or leave World View, and return later to completed results.

**Expected Behavior:**
- **System:** Runs tasks on Tokio background workers, persists state transitions to SQLite (`K7`), and pushes notifications (`H8`) or events when clients reconnect.
- **User:** Submits tasks and freely navigates away, closes the tab, or checks progress later via Dashboard, Quick Control, or messaging channels.

**System Relationship:**
Core to `A1`, `K7` (Persistent Task State), `H4` (WebSocket), and `H8` (Notifications).

**Important Constraints:**
- Must never depend on frontend keep-alive or World View rendering (`Section 2.3`).

---

#### F4 — Event Hooks

**Category:** Automation & Scheduling

**Definition:**
Internal event-driven triggers that execute configured actions, workflows, or notifications when specific Craftoria platform events occur (e.g., `task.completed`, `task.failed`, `file.changed`, `approval.requested`).

**Purpose:**
Enables reactive automation within Craftoria without polling.

**Expected Behavior:**
- **System:** Event Bus dispatches typed events (`Section 5.4`) to matching registered hooks, checking loop-prevention and permission rules before executing target actions.
- **User:** Configures event-to-action rules in the Control Dashboard or configuration files.

**System Relationship:**
Consumes `Section 5.4` Event Model; triggers `M6` (Workflow Pipelines), `A1` tasks, or `H8` (Notifications).

**Important Constraints:**
- Must prevent infinite hook recursion (e.g., a hook on `task.completed` triggering another task that triggers the same hook indefinitely).

---

#### F5 — Webhooks

**Category:** Automation & Scheduling

**Definition:**
Authenticated HTTP endpoints exposed by the Axum API Gateway allowing external services (e.g., GitHub, CI/CD, monitoring tools) to trigger Craftoria tasks or deliver payloads.

**Purpose:**
Integrates Craftoria into external automation ecosystems.

**Expected Behavior:**
- **System:** Receives HTTP POST requests on configured webhook routes, verifies signature/token authentication (`I8`) and rate limits (`Section 6.2`), validates payload, and dispatches the mapped task or workflow.
- **User:** Registers webhook endpoints, manages webhook secrets (`I4`), and inspects incoming webhook logs in the Dashboard.

**System Relationship:**
Exposed via `H3` (Centralized Gateway); protected by `I8` (Authentication), `I4` (Secret Management), and `I10` (Prompt-Injection Defense).

**Important Constraints:**
- Webhook payloads from external systems are **untrusted input** (`I10`) and must never be executed without authentication and validation.

---

#### F6 — Heartbeat

**Category:** Automation & Scheduling

**Definition:**
A periodic agent check-in loop that wakes on a configured interval to inspect pending work, monitor watched conditions, or run lightweight maintenance checks.

**Purpose:**
Allows agents to act proactively on ongoing goals or monitored states rather than waiting solely for explicit user prompts.

**Expected Behavior:**
- **System:** Triggers a lightweight check-in cycle on schedule; if no actionable condition is met, exits cleanly with minimal token/resource usage; if action is needed, creates or updates a task.
- **User:** Enables/configures heartbeat intervals and checklists per agent in the Dashboard.

**System Relationship:**
Uses `F2` (Recurring Jobs), `F7` (Persistent Job State), `M2` (Goal Management), and `K5` (Token & Cost Tracking).

**Important Constraints:**
- Must respect `W42` (Compute Budget) and avoid unnecessary model calls when no pending checks require LLM reasoning.

---

#### F7 — Persistent Job State

**Category:** Automation & Scheduling

**Definition:**
Durable SQLite persistence of all scheduled jobs, background tasks, next-run timestamps, retry counts, and execution checkpoints.

**Purpose:**
Ensures scheduled and background automation survives backend restarts, crashes, and container updates (`Section 10.2`, `Section 12.1`).

**Expected Behavior:**
- **System:** Updates job state transactionally in SQLite (`scheduled_jobs`, `tasks`, `task_events`); on startup, reconciles interrupted jobs according to recovery policy (`K6`).
- **User:** Restarts Craftoria or upgrades containers without losing scheduled jobs or in-flight job history.

**System Relationship:**
Pairs with `K7` (Persistent Task State), `K6` (Task Recovery), and `F1`–`F6`.

**Important Constraints:**
- Must use atomic SQLite transactions (`Section 5.1`) and idempotent job triggers (`Section 5.4`) to prevent duplicate runs on restart.

---

#### F8 — Retry Mechanism

**Category:** Automation & Scheduling

**Definition:**
Configurable retry policies for transient failures (such as provider timeouts, rate limits, or temporary network errors), supporting max attempt counts, exponential backoff, and jitter (`Section 4.3`).

**Purpose:**
Prevents transient external errors from failing autonomous or scheduled jobs prematurely.

**Expected Behavior:**
- **System:** Classifies errors as retryable vs. terminal; for retryable errors, waits per backoff policy, retries up to the configured limit, and falls back to `A7` (Model Fallback) or `FAILED` state if exhausted.
- **User:** Configures retry policies or views retry attempts in `K9` (Debugging UI) and `K2` (Structured Logs).

**System Relationship:**
Supports `A7` (Model Fallback), `F1`–`F6`, and `K6` (Task Recovery).

**Important Constraints:**
- Retries must be **bounded** (`Section 4.3`) and only applied to idempotent or safe-to-retry operations.

---

#### F9 — Pause & Resume

**Category:** Automation & Scheduling

**Definition:**
Ability to suspend an active task, background job, or scheduled automation (`PAUSED` state) and later resume execution from its saved state.

**Purpose:**
Gives users operational control when they need to inspect intermediate work, conserve resources, or temporarily halt automation.

**Expected Behavior:**
- **System:** Checkpoints current execution state (`K7`, `G7`), halts further model/tool calls for that task, and restores execution cleanly when resumed.
- **User:** Clicks Pause/Resume in Quick Control (`Section 7.2`), Control Dashboard, or via `M4` (Session Steering).

**System Relationship:**
Integrated with `E7` (Agent Lifecycle), `K7` (Persistent Task State), `M4` (Session Steering), and `Section 7.2` (Quick Control).

**Important Constraints:**
- Pausing must not corrupt in-flight file writes or lose pending approval states.

---

### G. Workspace & File Operations

#### G1 — Workspace Management

**Category:** Workspace & File Operations

**Definition:**
Backend management of user-configured workspaces (`workspaces` entity), each mapping to a project directory, configuration, artifacts directory, and associated agent/memory/permission settings.

**Purpose:**
Organizes user projects cleanly and establishes explicit filesystem boundaries for agent operations (`Section 6.1 #4`).

**Expected Behavior:**
- **System:** Registers workspace root paths, validates directory existence/permissions, tracks active workspace per session/task, and enforces `I6` (Workspace Isolation).
- **User:** Creates, selects, configures, and switches workspaces in the Control Dashboard (`Section 7.3`) or CLI (`L4`).

**System Relationship:**
Anchor for `B3` (Project Memory), `D2` (Filesystem Tools), `G2`–`G8`, `I6` (Workspace Isolation), and `W41` (World Workspace).

**Important Constraints:**
- Workspaces must reside in user-configured locations (`Section 12.1`) and be covered by `M9` (Backup & Restore).

---

#### G2 — File Read, Write & Edit

**Category:** Workspace & File Operations

**Definition:**
Core capabilities for agents to inspect file contents, create new files, and perform targeted edits within permitted workspace boundaries.

**Purpose:**
Forms the primary mechanism for coding, writing documentation, editing configs, and data processing tasks.

**Expected Behavior:**
- **System:** Invokes `D2` (Filesystem Tools) with path normalization and `I6` boundary checks, optionally triggering `G7` (Automatic Checkpoint) before destructive/broad edits.
- **User:** Reviews file diffs and modified files in the Workspace view or Git status (`G4`).

**System Relationship:**
Uses `D2` (Filesystem Tools), `G3` (Patch Management), `G7` (Automatic Checkpoint), and `I6` (Workspace Isolation).

**Important Constraints:**
- Writes outside permitted workspace boundaries must be denied (`Section 6.3`).

---

#### G3 — Patch Management

**Category:** Workspace & File Operations

**Definition:**
Structured representation, validation, previewing, and application of file diffs/patches rather than blind full-file overwrites.

**Purpose:**
Reduces accidental file corruption, makes agent edits easy to review, and supports clean approval or rollback.

**Expected Behavior:**
- **System:** Generates or accepts unified/structured patches, validates target context before applying atomically, and records patch metadata in task/tool logs.
- **User:** Inspects proposed patches during `I3` (Approval System) or after execution in the Dashboard.

**System Relationship:**
Supports `G2` (File Read, Write & Edit), `G4` (Git Integration), `G7` (Automatic Checkpoint), and `G8` (Rollback).

**Important Constraints:**
- Failed patch applications must leave target files unmodified (atomic or rolled back).

---

#### G4 — Git Integration

**Category:** Workspace & File Operations

**Definition:**
Structured integration with Git repositories inside workspaces to inspect status/diffs/history, manage branches, stage changes, and create commits.

**Purpose:**
Provides version-controlled safety and standard developer workflows when agents modify codebases.

**Expected Behavior:**
- **System:** Executes Git operations within the workspace scope under `D9` (Tool Permissions); high-risk Git actions (e.g., force push, history rewrite, branch deletion) require `I3` (Approval System).
- **User:** Reviews diffs, branches, and commits made by agents; approves remote pushes or destructive Git commands.

**System Relationship:**
Operates within `G1` (Workspace Management); complements `G3` (Patch Management) and `G7`–`G8` (Checkpoints/Rollback).

**Important Constraints:**
- Must never auto-push to remotes or expose Git credentials in logs (`I4`).

---

#### G5 — Artifact Management

**Category:** Workspace & File Operations

**Definition:**
Persistent storage, indexing, metadata tracking, and retrieval of deliverables (`artifacts` entity) produced by agent tasks—such as reports, code bundles, images, CSVs, and documents.

**Purpose:**
Gives users a dedicated, reliable place to find and download finished task outputs (`Section 2.4`).

**Expected Behavior:**
- **System:** Registers generated files in SQLite (`artifacts`) linked to `task_id` and `workspace_id`, stores files in Artifact Storage (`Section 5.3`), and emits events so `W40` (World Artifact) can optionally visualize them.
- **User:** Browses, previews, downloads, or exports artifacts from the Control Dashboard (`Section 7.3`) or World View (`W40`).

**System Relationship:**
Owned by Artifact Storage (`Section 5.3`); produced by `A1` / `E8` / `J3`; visualized by `W40` (Artifact) and `W22` (Loot); included in `M9` (Backup & Restore).

**Important Constraints:**
- Artifact Storage owns the authoritative deliverable files; deleting a world visual representation must not delete the underlying artifact unless explicitly requested.

---

#### G6 — File Context References

**Category:** Workspace & File Operations

**Definition:**
Mechanism allowing users and agents to attach or reference specific workspace files, directories, or line ranges as explicit context for a prompt or task.

**Purpose:**
Eliminates ambiguity about which files an agent should inspect or modify and avoids unnecessary full-repo scanning.

**Expected Behavior:**
- **System:** Resolves referenced paths within `I6` (Workspace Isolation), reads bounded slices into `A4` (Context Management), and records references in session history (`A10`).
- **User:** Selects or types file references in `H2` (Chat Interface) or task forms.

**System Relationship:**
Feeds `A4` (Context Management) and `D2` (Filesystem Tools); constrained by `I6` (Workspace Isolation).

**Important Constraints:**
- Referenced paths outside the permitted workspace must be rejected.

---

#### G7 — Automatic Checkpoint

**Category:** Workspace & File Operations

**Definition:**
Automated creation of recoverable snapshots/checkpoints before or during significant file edits, refactors, or multi-step task operations.

**Purpose:**
Provides a safety net so users can recover cleanly if an autonomous agent makes unintended changes (`Section 6.1 #7`).

**Expected Behavior:**
- **System:** Captures pre-edit state (`PROPOSED`: via patch reverse-diffs, snapshot copies, or Git-backed stash/commits where applicable) keyed to `task_id` and `step_id`.
- **User:** Sees checkpoint markers in the task timeline and can trigger `G8` (Rollback) if needed.

**System Relationship:**
Pairs directly with `G8` (Rollback), `G2` (File Read, Write & Edit), and `G3` (Patch Management).

**Important Constraints:**
- Checkpoint storage must be bounded/prunable (`PROPOSED`: retention policy) so disk usage does not grow unbounded.

---

#### G8 — Rollback

**Category:** Workspace & File Operations

**Definition:**
Restoration of supported workspace files or task resources to a previously recorded checkpoint (`G7`).

**Purpose:**
Allows quick recovery from unwanted agent edits, failed refactors, or interrupted operations.

**Expected Behavior:**
- **System:** Applies the stored checkpoint state atomically after verifying target state and logging the rollback in `I7` (Audit Logs) / `K2` (Structured Logs).
- **User:** Selects a checkpoint in the Dashboard or task history and confirms rollback.

**System Relationship:**
Consumes checkpoints from `G7` (Automatic Checkpoint); interacts with `G2`–`G4` and `I3` (Approval System for destructive/overwriting restores).

**Important Constraints:**
- Rollback must warn or require confirmation if manual user edits occurred after the checkpoint (`PROPOSED`).

---

### H. Communication & Gateway

#### H1 — Web UI

**Category:** Communication & Gateway

**Definition:**
The primary browser-based client application built with Svelte 5, TypeScript, and PixiJS, serving World View, Quick Control Popup, and the Control Dashboard (`Section 7`).

**Purpose:**
Provides the unified visual and operational interface for both local and self-hosted cloud users.

**Expected Behavior:**
- **System:** Served statically or via reverse proxy; communicates exclusively with the Axum backend over HTTP/WebSocket (`Section 2.3`). Opens into World View (`Section 7.1`) while allowing direct navigation to Control Dashboard (`Section 7.5`).
- **User:** Interacts with agents, monitors tasks, configures the platform, and explores the 2D world from any supported desktop or small-screen browser (`Section 7.5`).

**System Relationship:**
Presentation Domain (`Section 1.3`); connects to `H3` (Centralized Gateway) and `H4` (WebSocket).

**Important Constraints:**
- Must never execute the agent runtime in the browser (`Section 2.3`).
- Must still open and remain usable when no AI provider is connected (`Section 1.2 #10`).

---

#### H2 — Chat Interface

**Category:** Communication & Gateway

**Definition:**
A conversational UI within Craftoria where users submit prompts, attach `G6` (File Context References) or `J1`/`J4` multimodal inputs, view `A8` streaming responses, and respond to `M3` clarification or `I3` approval prompts.

**Purpose:**
Provides an intuitive, direct interaction channel for beginners and advanced users alike.

**Expected Behavior:**
- **System:** Sends user messages to `A9` (Session Management) via `H3`/`H4`, streams model/tool progress back in real time, and persists turns in `A10` (Conversation History).
- **User:** Chats with the Main Agent or specific agents from the Control Dashboard or overlay panels.

**System Relationship:**
Part of `H1` (Web UI); integrates with `A8` (Response Streaming), `A9` (Session Management), `A10` (Conversation History), `M3` (Human-in-the-Loop), and `M4` (Session Steering).

**Important Constraints:**
- Rendered markdown/HTML from model or tool outputs must be sanitized to prevent XSS.

---

#### H3 — Centralized Gateway

**Category:** Communication & Gateway

**Definition:**
The Axum-based HTTP API and WebSocket gateway (`crates/craftoria/src/api/`) that acts as the single entry point for all client UIs, CLI requests, webhooks, and messaging channel adapters.

**Purpose:**
Centralizes authentication, authorization, rate limiting, routing, and request validation (`Section 2.2`, `Section 6.2`).

**Expected Behavior:**
- **System:** Terminates HTTP/WebSocket connections, enforces `I8` (Authentication), `I9` (Authorization), and rate limits, and dispatches commands to Application Services.
- **User:** Experiences consistent behavior, security, and session state whether using Web UI, CLI, or external channels.

**System Relationship:**
Front door for `H1`, `H4`–`H7`, `F5` (Webhooks), `L3` (API Server), and `L4` (CLI).

**Important Constraints:**
- All state-changing requests must pass through the backend gateway (`Section 2.3`).

---

#### H4 — WebSocket

**Category:** Communication & Gateway

**Definition:**
Persistent bidirectional real-time transport over the Axum gateway delivering streaming model tokens, task status updates, approval requests, notifications, and World Event Adapter updates.

**Purpose:**
Keeps Control Dashboard, Quick Control, and World View synchronized in real time without polling.

**Expected Behavior:**
- **System:** Authenticates WebSocket handshakes (`Section 6.2`), subscribes clients to relevant event streams (`Section 5.4`), and throttles/batches high-frequency world updates (`Section 10.3`).
- **User:** Sees live token streaming, instant status changes, and real-time agent animations in World View.

**System Relationship:**
Connects `H3` (Centralized Gateway) to `H1` (Web UI), `A8` (Response Streaming), `H8` (Notifications), and World Event Adapter.

**Important Constraints:**
- Requires **Secure WebSocket authentication** (`Section 6.2`).
- Must limit event volume sent to the frontend so rendering stays smooth (`Section 10.3`).

---

#### H5 — Telegram Integration

**Category:** Communication & Gateway

**Definition:**
An optional messaging channel adapter allowing the user to interact with their Craftoria agents, receive notifications, and approve/steer tasks via Telegram.

**Purpose:**
Enables remote, mobile-friendly interaction with Craftoria when away from the desktop browser.

**Expected Behavior:**
- **System:** Connects via Telegram Bot API (polling or webhook via `H3`), verifies authorized sender/device identity (`H10`, `I8`), maps messages to `H9` (Multi-Channel Sessions), and relays agent responses/approvals.
- **User:** Sends prompts and receives task updates or approval prompts in a private Telegram chat.

**System Relationship:**
Connects through `H3` (Centralized Gateway) and `H9` (Multi-Channel Sessions); protected by `I4` (Secret Management) and `I8` (Authentication).

**Important Constraints:**
- Single-user/private: must strictly restrict access to verified owner accounts/chats.
- Bot tokens must be stored via `I4` (Secret Management).

---

#### H6 — Discord Integration

**Category:** Communication & Gateway

**Definition:**
An optional messaging channel adapter allowing the user to interact with Craftoria agents and receive updates via Discord.

**Purpose:**
Provides an additional remote communication channel for users who already operate in Discord.

**Expected Behavior:**
- **System:** Connects via Discord bot/gateway, authenticates authorized user/channel IDs, routes messages to `H9` (Multi-Channel Sessions), and delivers responses and notifications.
- **User:** Interacts with Craftoria from Discord DMs or a private server channel.

**System Relationship:**
Connects through `H3` (Centralized Gateway) and `H9` (Multi-Channel Sessions); protected by `I4` and `I8`.

**Important Constraints:**
- Must enforce strict sender/channel allowlisting so unauthorized Discord users cannot issue agent commands.

---

#### H7 — WhatsApp Integration

**Category:** Communication & Gateway

**Definition:**
An optional messaging channel adapter enabling interaction with Craftoria agents via WhatsApp using a supported integration mechanism.

**Purpose:**
Allows users to check task status, send requests, and receive alerts from WhatsApp.

**Expected Behavior:**
- **System:** Bridges authorized WhatsApp messages through `H3` (Centralized Gateway) into `H9` (Multi-Channel Sessions) and returns formatted replies/notifications.
- **User:** Sends commands and receives task notifications on WhatsApp.

**System Relationship:**
Connects through `H3` and `H9`; relies on `I4` (Secret Management) and `I8` (Authentication).

**Important Constraints:**
- `OPEN DECISION`: Exact WhatsApp transport/bridge mechanism (e.g., official Business Cloud API vs. local bridge) is not specified in the reference.
- Must enforce strict sender verification and privacy protections.

---

#### H8 — Notifications

**Category:** Communication & Gateway

**Definition:**
A cross-channel alerting system that notifies the user of task completions, failures, approval requests (`I3`), clarification prompts (`M3`), and system warnings.

**Purpose:**
Keeps the user informed of background agent activity without requiring constant monitoring of World View or Dashboard (`Section 1.2 #4`).

**Expected Behavior:**
- **System:** Generates notification events with severity and action links, delivering them to Web UI (`Section 7.1–7.2`), `H4` (WebSocket), and configured external channels (`H5`–`H7`).
- **User:** Sees non-intrusive notifications in World View / Quick Control and can jump straight to the relevant task or approval.

**System Relationship:**
Triggered by `A1`, `F3`, `F4`, `I3`, and `M3`; delivered via `H1`, `H4`, and `H5`–`H7`.

**Important Constraints:**
- Must not overwhelm or excessively interrupt the user's work (`Section 7.5`).

---

#### H9 — Multi-Channel Sessions

**Category:** Communication & Gateway

**Definition:**
Session routing and continuity management that lets conversations and tasks span Web UI, CLI, Telegram, Discord, and WhatsApp while preserving session identity and context rules.

**Purpose:**
Allows a user to start a task on desktop Web UI and check or steer it later from a messaging channel without losing context.

**Expected Behavior:**
- **System:** Maps channel-specific thread/chat identifiers to Craftoria `sessions` (`A9`), enforces consistent permission profiles, and synchronizes state across connected channels.
- **User:** Continues or inspects an active session seamlessly across Web UI and enabled messaging channels.

**System Relationship:**
Extends `A9` (Session Management); used by `H2` (Chat), `H5`–`H7` (Messaging Channels), and `L4` (CLI).

**Important Constraints:**
- Channel mapping must require explicit binding/authentication (`H10`, `I8`) to prevent session hijacking.

---

#### H10 — Device Authentication

**Category:** Communication & Gateway

**Definition:**
Verification and trust management for client devices (browsers, CLI installations, or mobile endpoints) before granting access to protected Craftoria APIs and channels.

**Purpose:**
Prevents unauthorized devices from accessing a local or self-hosted Craftoria instance, its workspaces, or its secrets.

**Expected Behavior:**
- **System:** Issues/verifies device credentials or tokens (`PROPOSED`: pairing code / device token), records trusted devices, and supports revoking lost/untrusted devices.
- **User:** Approves or pairs new devices and revokes access from the Control Dashboard.

**System Relationship:**
Part of `I8` (Authentication) and `I7` (Audit Logs); protects `H3` (Centralized Gateway) and `H4` (WebSocket).

**Important Constraints:**
- Mandatory for self-hosted cloud deployments (`Section 12.1`).

---

### I. Security & Permissions

#### I1 — Permission Profiles

**Category:** Security & Permissions

**Definition:**
Named, configurable bundles of access rules (`permissions` entity) defining which tools, workspaces, network scopes, and risk tiers an agent, role, or skill may use.

**Purpose:**
Simplifies applying least privilege (`Section 6.1 #2`) consistently across agents and subagents.

**Expected Behavior:**
- **System:** Attaches a permission profile to every agent (`E5`), subagent (`E1`), and skill (`C5`), evaluating all tool and resource requests against it at runtime.
- **User:** Selects preset profiles (e.g., Read-Only, Standard Developer, Restricted) or customizes profiles in the Control Dashboard (`Section 7.3`).

**System Relationship:**
Governs `D9` (Tool Permissions), `E3` (Agent Isolation), `I2` (Allow/Deny Tool Lists), and `I3` (Approval System).

**Important Constraints:**
- Default-deny (`Section 6.1 #1`): any capability not explicitly granted by the profile is denied.

---

#### I2 — Allow/Deny Tool Lists

**Category:** Security & Permissions

**Definition:**
Explicit allowlists and denylists specifying which registered tools (`D1`) or command patterns an agent is permitted or forbidden to invoke.

**Purpose:**
Provides deterministic, hard boundaries on agent capabilities regardless of model reasoning or prompt wording.

**Expected Behavior:**
- **System:** Evaluates denylist first (explicit deny always wins), then allowlist, before exposing tool schemas to the model and before executing any tool call (`A3`).
- **User:** Configures tool allowlists/denylists per agent or profile in the Control Dashboard.

**System Relationship:**
Enforced by `D9` (Tool Permissions) and `A3` (Tool Calling); configured inside `I1` (Permission Profiles).

**Important Constraints:**
- `Prohibited` tools/operations are always rejected (`Section 4.4`) and cannot be overridden by agent autonomy.

---

#### I3 — Approval System

**Category:** Security & Permissions

**Definition:**
A backend gate (`approvals` entity) that pauses execution (`AWAITING_APPROVAL`) and requires explicit human confirmation before executing `High`-risk (or configured `Medium`-risk) operations.

**Purpose:**
Keeps the human in control of destructive, irreversible, security-sensitive, or externally impactful actions (`Section 4.4`, `Section 6.1 #3`).

**Expected Behavior:**
- **System:** Intercepts gated tool calls, skill activations (`C6`, `M1`), or commands; persists an approval request; emits `H8` (Notifications); and waits until the user approves or denies (or times out safely).
- **User:** Reviews the exact action, target resource, and risk details in Quick Control, Dashboard, or messaging channel, then approves or denies.

**System Relationship:**
Enforced in `A1`, `A3`, `D2`–`D4`, `G4`, `M1`, and `Section 4.4`; recorded in `I7` (Audit Logs).

**Important Constraints:**
- Approval gates must **never** be bypassed due to high agent autonomy settings (`Section 4.4`).

---

#### I4 — Secret Management

**Category:** Security & Permissions

**Definition:**
Dedicated secure storage, injection, and output-redaction system for sensitive credentials (AI provider API keys, webhook secrets, channel tokens, passwords).

**Purpose:**
Prevents credential leakage into prompts, model context, conversation history, tool logs, audit logs, or unencrypted backups (`Section 6.1 #5`, `Section 6.3`, `Section 12.3`).

**Expected Behavior:**
- **System:** Stores secrets encrypted/isolated outside ordinary config/logs, injects them only at the adapter/tool boundary when needed, and scrubs known secret patterns from logs, errors, and UI payloads.
- **User:** Adds, rotates, or deletes API keys and credentials in a dedicated Secrets/Providers section of the Dashboard or CLI.

**System Relationship:**
Protects `A6` / `L2` (Providers), `F5` (Webhooks), `H5`–`H7` (Channels), `D11` (Execution Logs), `K2` (Structured Logs), and `M9` (Backup & Restore).

**Important Constraints:**
- Secrets must **never** be included in plaintext backups (`Section 12.3`) or exposed to untrusted prompts/tools.

---

#### I5 — Sandbox Execution

**Category:** Security & Permissions

**Definition:**
Execution of potentially risky tools, terminal commands, plugins, or custom scripts inside restricted environments with constrained filesystem, process, network, and CPU/memory access.

**Purpose:**
Limits blast radius if an agent runs buggy code, untrusted scripts, or falls victim to prompt injection (`Section 6.2–6.3`).

**Expected Behavior:**
- **System:** Runs eligible operations inside configured sandbox boundaries, enforcing timeouts, working-directory restrictions, and resource caps.
- **User:** Configures sandbox strictness in Security Settings / Permission Profiles.

**System Relationship:**
Protects `D3` (Terminal Tools), `D4` (Process Management), `D8` (Custom Tools), and `L1` (Plugin System).

**Important Constraints:**
- `OPEN DECISION` / Architectural Gap: Exact OS-level isolation mechanism (e.g., OS sandbox, seccomp/namespaces, WASM, or separate worker container) inside the single-container Docker MVP (`Section 12.2`) is not yet specified.

---

#### I6 — Workspace Isolation

**Category:** Security & Permissions

**Definition:**
Strict enforcement that agents, subagents, and tools operate only within their assigned workspace directory boundaries (`Section 6.1 #4`).

**Purpose:**
Prevents agents working on Project A from reading, modifying, or deleting files in Project B or sensitive host/system directories.

**Expected Behavior:**
- **System:** Canonicalizes all file/command paths against the active `workspace_id` root (`G1`), rejecting symlinks or relative paths (`../`) that resolve outside permitted boundaries, and logs violations to `I7`.
- **User:** Assigns workspaces per session/agent and trusts that unrelated directories remain untouched.

**System Relationship:**
Enforced across `D2` (Filesystem Tools), `G1`–`G8`, `B3` (Project Memory), and `E3` (Agent Isolation).

**Important Constraints:**
- Subagents must not access workspaces outside their granted permission scope (`Section 10.2`).

---

#### I7 — Audit Logs

**Category:** Security & Permissions

**Definition:**
Tamper-evident/append-only security log (`audit_logs` entity) recording authentication events, permission changes, approval decisions, policy denials, secret access events, and high-risk operations.

**Purpose:**
Provides accountability and forensic traceability for all security-relevant actions (`Section 6.1 #6`).

**Expected Behavior:**
- **System:** Owned by the Audit System (`Section 5.3`); records actor, action, target, decision (`allow`/`deny`/`approve`), correlation ID, and timestamp in SQLite, redacting secrets (`I4`).
- **User:** Inspects and exports audit logs from the Control Dashboard (`Section 7.3`) or `M8` (Data Export).

**System Relationship:**
Receives events from `I3`, `I8`, `I9`, `D9`, and `H10`; distinct from general `K2` (Structured Logs).

**Important Constraints:**
- Audit records must not be silently truncated or overwritten by normal agent operations.

---

#### I8 — Authentication

**Category:** Security & Permissions

**Definition:**
Verification of user, API client, or device identity before granting access to protected Craftoria endpoints, WebSocket streams, or UI views (`Section 6.2`).

**Purpose:**
Protects self-hosted cloud instances (and optionally local instances) from unauthorized external access (`Section 12.1`).

**Expected Behavior:**
- **System:** Validates credentials/tokens on HTTP requests, WebSocket upgrades (`H4`), webhooks (`F5`), and CLI/API calls (`L3`) before establishing an authenticated session.
- **User:** Logs in when accessing a protected/VPS instance or authenticates API clients with issued tokens.

**System Relationship:**
Precedes `I9` (Authorization); integrates with `H3` (Centralized Gateway), `H10` (Device Authentication), and `I7` (Audit Logs).

**Important Constraints:**
- Mandatory for self-hosted cloud (VPS) deployments (`Section 12.1`).
- Single-user/private model: authentication protects the owner's instance rather than implementing multi-user/multiplayer accounts.
- `OPEN DECISION`: Exact auth mechanism (e.g., password + session cookie, JWT, API keys) is not yet finalized in the reference.

---

#### I9 — Authorization

**Category:** Security & Permissions

**Definition:**
Post-authentication verification that the caller (user, device, channel, or agent) has permission to perform the requested operation on the target resource.

**Purpose:**
Ensures authenticated clients, scoped API tokens, and agents cannot perform actions outside their granted privileges.

**Expected Behavior:**
- **System:** Checks identity/role/token scopes and `I1` (Permission Profiles) at the Axum gateway and application service layer before executing operations.
- **User:** Manages token scopes and agent permission profiles in the Control Dashboard.

**System Relationship:**
Follows `I8` (Authentication); works with `I1` (Permission Profiles) and `D9` (Tool Permissions).

**Important Constraints:**
- Must enforce **default deny** (`Section 6.1 #1`) on missing or ambiguous permissions.

---

#### I10 — Prompt-Injection Defense

**Category:** Security & Permissions

**Definition:**
Multi-layered defenses against malicious instructions embedded in untrusted external inputs—such as webpages, fetched files, tool outputs, MCP responses, emails, or webhook payloads (`Section 6.3`).

**Purpose:**
Prevents attackers from hijacking agent behavior, exfiltrating secrets, or triggering unauthorized tool calls via poisoned data (`Section 6.1 #8`).

**Expected Behavior:**
- **System:** Clearly delimits/tags untrusted external content in context (`A4`), enforces deterministic `I2` (Allow/Deny Tool Lists) and `I3` (Approval System) regardless of model output, and blocks suspicious instruction overrides or secret-exfiltration patterns.
- **User:** Protected automatically when agents browse the web (`D5`, `D6`), read external repos/files, or call third-party MCP tools (`D7`).

**System Relationship:**
Guards `A4` (Context Management), `D5` (Web Search & Fetch), `D6` (Browser Automation), `D7` (MCP Integration), `F5` (Webhooks), and `J7` (Document Processing).

**Important Constraints:**
- Model outputs influenced by untrusted data must never bypass `I3` (Approval System) or `I6` (Workspace Isolation).

---

### J. Multimodal

#### J1 — Image Understanding & Input

**Category:** Multimodal

**Definition:**
Ability for users to attach or reference images in chat/tasks and for the runtime to encode and pass them to vision-capable AI models.

**Purpose:**
Lets agents work with screenshots, diagrams, UI mockups, error captures, and pixel-art/visual assets directly.

**Expected Behavior:**
- **System:** Validates image format/size, stores or references it safely, checks whether the selected model supports image input via `A6` (Provider Router), and formats the multimodal payload per provider adapter (`L2`).
- **User:** Uploads or drags images into `H2` (Chat Interface) or references workspace images in tasks.

**System Relationship:**
Pairs with `J2` (Vision), `A6` (Provider Router), `L2` (Provider Adapters), and `G5` (Artifact Management).

**Important Constraints:**
- Must not assume every configured provider/model supports image inputs (`Section 4.3`); must return a clear capability error or route to a capable model.

---

#### J2 — Vision

**Category:** Multimodal

**Definition:**
Analytical capability enabling agents to interpret visual content—identifying UI elements, reading text/OCR, inspecting layouts, debugging visual bugs, or analyzing screenshots from `D6` (Browser Automation).

**Purpose:**
Extends agent problem-solving beyond plain text into visual inspection and verification workflows.

**Expected Behavior:**
- **System:** Routes visual analysis prompts to vision-capable models (`A6`), returning structured observations or action coordinates (e.g., for browser/UI tasks).
- **User:** Receives accurate explanations, extracted text, or visual debugging feedback from uploaded or captured images.

**System Relationship:**
Builds on `J1` (Image Understanding & Input); supports `D6` (Browser Automation) and `J7` (Document Processing).

**Important Constraints:**
- Visual content from external sources (e.g., screenshots of untrusted websites) can carry visual prompt injections and remains subject to `I10` (Prompt-Injection Defense).

---

#### J3 — Image Generation

**Category:** Multimodal

**Definition:**
Capability for agents to generate images via compatible image-generation providers or tools and save them as tracked task artifacts (`G5`).

**Purpose:**
Supports creating illustrations, diagrams, concept art, or reference sprites directly within agent workflows.

**Expected Behavior:**
- **System:** Dispatches generation requests through compatible provider adapters (`L2`) or tools (`D1`), tracks token/generation cost (`K5`), and saves output files to `G5` (Artifact Management).
- **User:** Requests image generation in chat/workflows and previews/downloads the resulting artifacts.

**System Relationship:**
Uses `L2` (Provider Adapters) / `D1` (Tool Registry), `G5` (Artifact Management), and `K5` (Token & Cost Tracking).

**Important Constraints:**
- Generated images intended for Craftoria's own game assets must still pass `Section 9.5–9.6` validation and licensing checks if integrated into the world.

---

#### J4 — Audio Input

**Category:** Multimodal

**Definition:**
Support for users to record or upload audio clips as input to Craftoria sessions and tasks.

**Purpose:**
Enables voice-based interaction and processing of recorded meetings, voice notes, or audio files.

**Expected Behavior:**
- **System:** Accepts supported audio formats via `H2` (Chat Interface) or `H5`–`H7` (Messaging Channels), validates file size/type, and routes either directly to audio-capable models (`L2`) or through `J5` (Speech-to-Text).
- **User:** Records voice messages or uploads audio files into a session.

**System Relationship:**
Feeds `J5` (Speech-to-Text) and `A6` (Provider Router); usable across `H2` and `H5`–`H7`.

**Important Constraints:**
- Audio uploads must enforce size limits and format validation to prevent resource exhaustion.

---

#### J5 — Speech-to-Text

**Category:** Multimodal

**Definition:**
Transcription of supported spoken audio inputs into text for downstream agent reasoning, search, or summarization.

**Purpose:**
Allows voice commands and audio recordings to work with any text-based LLM, even when the primary model lacks native audio input.

**Expected Behavior:**
- **System:** Processes audio via a configured STT provider or local engine, attaches the transcript to `A4` (Context Management) / `A10` (Conversation History), and logs usage (`K5`).
- **User:** Sees transcribed text alongside their audio input and receives normal agent execution.

**System Relationship:**
Follows `J4` (Audio Input); feeds `A1` (Autonomous Tool-Calling Loop) and `A10` (Conversation History).

**Important Constraints:**
- Transcription failures must surface clear errors without silently dropping user input.

---

#### J6 — Text-to-Speech

**Category:** Multimodal

**Definition:**
Synthesis of agent text responses or summaries into spoken audio using compatible TTS services or local speech engines.

**Purpose:**
Supports accessibility, hands-free status updates, and audio output workflows.

**Expected Behavior:**
- **System:** Converts selected response text into audio (`OGG`/`WAV`/`MP3`, `PROPOSED`: configurable voice/provider), caches or stores as an artifact (`G5`), and streams/delivers to the client.
- **User:** Plays spoken responses in Web UI or receives voice notes in supported channels.

**System Relationship:**
Uses `L2` (Provider Adapters) / `D1` (Tools), `K5` (Token & Cost Tracking), and `H1` / `H5`–`H7`.

**Important Constraints:**
- Optional capability; must gracefully degrade to text-only if no TTS provider is configured.

---

#### J7 — Document Processing

**Category:** Multimodal

**Definition:**
Ingestion and extraction of structured text, tables, and metadata from supported document formats (e.g., PDF, Markdown, CSV, JSON, plain text, office documents) for use in agent tasks.

**Purpose:**
Allows agents to analyze reports, specifications, logs, and data files without manual conversion.

**Expected Behavior:**
- **System:** Parses supported documents in the backend, extracts bounded text/sections (using `J2` Vision if OCR/page rendering is needed), and makes content available to `A4` (Context Management) or `B3` (Project Memory).
- **User:** Uploads or references documents in workspaces/chat and asks the agent to summarize, query, or transform them.

**System Relationship:**
Interacts with `G1` (Workspace), `G6` (File Context References), `J2` (Vision), and `I10` (Prompt-Injection Defense).

**Important Constraints:**
- External documents are **untrusted content** (`I10`) and must be parsed safely with size/page limits.

---

### K. Observability & Reliability

#### K1 — Distributed Tracing

**Category:** Observability & Reliability

**Definition:**
End-to-end correlation and span tracing (`tracing` crate, `correlation_id`, `causation_id` per `Section 5.4`) across API requests, agent loops, subagent delegations, tool executions, provider calls, and world event adapters.

**Purpose:**
Makes complex multi-agent and async Tokio execution paths debuggable and pinpoints latency or failure bottlenecks.

**Expected Behavior:**
- **System:** Propagates trace/correlation IDs across all Tokio tasks, subagent spawns (`E9`), HTTP requests (`Reqwest`), and event bus messages (`Section 5.4`).
- **User:** Traces a single user request from Gateway -> Main Agent -> Subagents -> Tools -> World Event Adapter in `K9` (Debugging UI).

**System Relationship:**
Built on `tracing` (`Section 2.1`) and `Section 5.4` Event Model; feeds `K2` (Structured Logs) and `K9` (Debugging UI).

**Important Constraints:**
- Trace attributes must never record unredacted secrets (`I4`).

---

#### K2 — Structured Logs

**Category:** Observability & Reliability

**Definition:**
Machine-parseable, leveled log records (JSON/structured fields via `tracing`) capturing system, gateway, agent, provider, and world-adapter events.

**Purpose:**
Enables fast filtering, searching, and root-cause analysis in both local and Dockerized cloud deployments.

**Expected Behavior:**
- **System:** Emits structured logs with timestamp, level, component, `correlation_id`, `task_id`, and event details to stdout/file/SQLite as configured.
- **User:** Searches and filters logs in Control Dashboard (`Section 7.3`), `K9` (Debugging UI), or Docker logs.

**System Relationship:**
Complements `K1` (Distributed Tracing), `D11` (Execution Logs), and `I7` (Audit Logs).

**Important Constraints:**
- Must apply secret redaction (`I4`) before emitting logs.

---

#### K3 — Error Tracking

**Category:** Observability & Reliability

**Definition:**
Centralized capture, categorization, and persistence of runtime errors—covering provider timeouts, rate limits, tool failures, validation errors, database errors, and asset/world errors (`Section 4.3`).

**Purpose:**
Ensures failures are visible, diagnosable, and never silently swallowed as fake successes (`Section 4.2`).

**Expected Behavior:**
- **System:** Captures structured error codes, stack/context metadata, affected `task_id`/`agent_id`, and recovery action taken (retried, fell back, failed), surfacing alerts via `H8`.
- **User:** Reviews grouped or recent errors in the Dashboard and `K9` (Debugging UI).

**System Relationship:**
Feeds `K9` (Debugging UI), `H8` (Notifications), `F8` (Retry Mechanism), and `A7` (Model Fallback).

**Important Constraints:**
- Error messages shown in UI must remain informative without leaking internal secrets (`I4`).

---

#### K4 — Runtime Monitoring

**Category:** Observability & Reliability

**Definition:**
Live tracking of backend and runtime operational metrics—active tasks, running subagents, Tokio/process health, queue depths, memory/CPU usage, and WebSocket client connections.

**Purpose:**
Helps users and operators detect resource pressure, runaway loops, or performance degradation early (`Section 10.3`).

**Expected Behavior:**
- **System:** Samples runtime indicators periodically and exposes them via API/WebSocket to the Control Dashboard.
- **User:** Monitors system load, active agents, and bottlenecks in the Dashboard.

**System Relationship:**
Supports `K8` (Health Checks), `K9` (Debugging UI), and `W42` (Compute Budget).

**Important Constraints:**
- Monitoring overhead must remain lightweight so it does not degrade low-end devices (`Section 10.3`).

---

#### K5 — Token & Cost Tracking

**Category:** Observability & Reliability

**Definition:**
Accounting of input/output/cached tokens and estimated monetary costs per provider, model, agent, session, and task.

**Purpose:**
Gives users visibility into AI spend, enforces `W42` (Compute Budget), and supports cost-aware routing (`A6`).

**Expected Behavior:**
- **System:** Extracts token usage from provider responses (or estimates when unavailable, clearly marked), computes estimated cost from configured model pricing, and aggregates totals in SQLite.
- **User:** Inspects token and cost breakdowns in the Control Dashboard (`Section 7.3` *Costs*) and sees budget usage in `W42`.

**System Relationship:**
Receives usage from `L2` (Provider Adapters) and `A6` (Provider Router); feeds `W42` (Compute Budget) and `M8` (Data Export).

**Important Constraints:**
- Must remain strictly separate from `W29` (XP) and `W32` (Mana) (`Section 7.3`, `Part III 3.3 #8`).

---

#### K6 — Task Recovery

**Category:** Observability & Reliability

**Definition:**
Automatic or user-triggered recovery of tasks interrupted by backend crashes, restarts, network drops, or transient provider outages (`Section 2.3`, `Section 4.3`).

**Purpose:**
Prevents loss of long-running agent work across restarts or container upgrades (`Section 10.2`).

**Expected Behavior:**
- **System:** On startup, scans `tasks` and `scheduled_jobs` in SQLite for tasks left in non-terminal `RUNNING` states; applies recovery policy (resume from last persisted checkpoint, mark `PAUSED` for user confirmation, or mark `FAILED` if non-recoverable).
- **User:** Sees interrupted tasks cleanly restored or flagged for resumption after a restart instead of vanishing.

**System Relationship:**
Depends on `K7` (Persistent Task State), `F7` (Persistent Job State), and `G7` (Automatic Checkpoint).

**Important Constraints:**
- Recovery must use idempotent event/step handling (`Section 5.4`) so recovered steps do not duplicate side effects or progression rewards.

---

#### K7 — Persistent Task State

**Category:** Observability & Reliability

**Definition:**
Transactional persistence of every task (`tasks` entity) and its state-transition history (`task_events` entity) in SQLite.

**Purpose:**
Establishes the backend database as the single authoritative source of truth for all task execution (`Section 1.2 #2`, `Section 2.3`).

**Expected Behavior:**
- **System:** Persists task creation, plan, current lifecycle state (`Section 4.2`), step outputs, errors, and completion/artifact links in SQLite WAL mode.
- **User:** Queries accurate task status at any time from Dashboard, Quick Control, World View, or CLI.

**System Relationship:**
Owned by Agent Domain (`Section 5.3`); consumed by `A1`, `F3`, `K6`, and World Event Adapter.

**Important Constraints:**
- World View or PixiJS state must never overwrite or determine `tasks` state (`Section 2.3`).

---

#### K8 — Health Checks

**Category:** Observability & Reliability

**Definition:**
Diagnostic endpoints and internal probes reporting the health and readiness of the Craftoria backend, SQLite database, configured AI providers, MCP servers, and communication channels (`Section 12.4`).

**Purpose:**
Supports Docker container health checks, self-hosted monitoring, and quick troubleshooting when an external dependency is down.

**Expected Behavior:**
- **System:** Exposes `/health` / readiness endpoints on the Axum gateway (`H3`) and periodically checks subsystem status without blocking task execution.
- **User:** Sees component health indicators in Control Dashboard and Docker health status.

**System Relationship:**
Exposed by `H3` (Centralized Gateway); used by `Section 12.4` (Deployment Requirements) and `K4` (Runtime Monitoring).

**Important Constraints:**
- Craftoria must still start and report healthy core/UI availability even if external AI providers are unreachable (`Section 1.2 #10`).

---

#### K9 — Debugging UI

**Category:** Observability & Reliability

**Definition:**
Dedicated diagnostic views inside the Control Dashboard for inspecting task timelines, `K1` trace trees, `D11` tool call payloads, `K2` structured logs, `K3` errors, context/compaction state, and world-event mappings.

**Purpose:**
Gives developers and advanced users full visibility into why an agent behaved a certain way or why a task failed.

**Expected Behavior:**
- **System:** Queries persisted traces, `task_events`, `tool_executions`, and `audit_logs` via `H3`, supporting filtering by task, agent, severity, and correlation ID.
- **User:** Drills down from any failed or slow task into exact prompts (secret-redacted), tool inputs/outputs, and error details.

**System Relationship:**
Part of `H1` (Control Dashboard); aggregates `D11`, `K1`, `K2`, `K3`, and `K7`.

**Important Constraints:**
- Must enforce secret redaction (`I4`) across all displayed payloads.

---

### L. Extensibility & Developer Platform

#### L1 — Plugin System & Lifecycle

**Category:** Extensibility & Developer Platform

**Definition:**
A structured extensibility framework supporting third-party or custom Craftoria plugins through explicit lifecycle phases: install, validate, initialize, activate, execute, deactivate, update, and uninstall.

**Purpose:**
Allows extending Craftoria with new tools, integrations, or behaviors without modifying core Rust source code.

**Expected Behavior:**
- **System:** Manages plugin manifests, verifies declared permissions (`I1`), isolates execution (`I5`), tracks lifecycle state, and emits audit events (`I7`).
- **User:** Installs, configures, enables/disables, updates, and removes plugins in the Control Dashboard or CLI.

**System Relationship:**
Integrates with `D1` (Tool Registry), `I1`–`I3` (Permissions & Approvals), `I5` (Sandbox Execution), and `L7` (Extension SDK).

**Important Constraints:**
- Installed plugins are **never implicitly trusted** (`Section 6.3`).
- `OPEN DECISION`: Plugin trust, signing, and distribution policy (`Section 15`).

---

#### L2 — Provider Adapters & Custom Providers

**Category:** Extensibility & Developer Platform

**Definition:**
A uniform Rust adapter trait/interface abstracting AI model providers—built-in support for OpenAI, Anthropic, OpenAI-compatible endpoints, Ollama (local), and user-defined custom providers (`Section 2.2`).

**Purpose:**
Prevents vendor lock-in and lets users run local models, cloud models, or private enterprise endpoints interchangeably.

**Expected Behavior:**
- **System:** Translates Craftoria's internal chat, streaming (`A8`), tool-calling (`A3`), and multimodal (`J1`–`J6`) requests into each provider's wire format via `Reqwest`, normalizing responses, errors, and token usage (`K5`).
- **User:** Adds/tests providers and models in the Control Dashboard (`Section 7.3`) or config (`L5`).

**System Relationship:**
Used by `A6` (Provider Router), `A7` (Model Fallback), and `K5` (Token & Cost Tracking); protected by `I4` (Secret Management).

**Important Constraints:**
- Adapters must explicitly declare supported capabilities (streaming, tools, vision, audio) rather than assuming feature parity.

---

#### L3 — API Server & OpenAI-Compatible API

**Category:** Extensibility & Developer Platform

**Definition:**
Documented REST/WebSocket APIs exposed by the Axum gateway (`H3`), including an optional OpenAI-compatible chat/completions endpoint so external tools and IDE clients can route requests through Craftoria.

**Purpose:**
Allows external scripts, editors, and local tools to leverage Craftoria's agents, memory, and routing layer.

**Expected Behavior:**
- **System:** Serves Craftoria native REST endpoints and OpenAI-compatible routes under `I8` (Authentication), `I9` (Authorization), and rate limiting (`Section 6.2`).
- **User:** Generates API tokens (`I8`/`I4`) and connects external tools to Craftoria's local or self-hosted endpoint.

**System Relationship:**
Built on `H3` (Centralized Gateway); delegates to `A6` (Provider Router) and `A1`/`A9` (Agent Runtime).

**Important Constraints:**
- Must require authentication (`I8`) whenever exposed beyond localhost/trusted boundaries (`Section 12.1`).

---

#### L4 — CLI

**Category:** Extensibility & Developer Platform

**Definition:**
A Clap-based command-line interface (`Section 2.1`) for starting/stopping Craftoria, managing configuration, running tasks, inspecting status/logs, managing backups, and developer workflows.

**Purpose:**
Supports headless operation, scripting, server administration, and power-user workflows without requiring a browser.

**Expected Behavior:**
- **System:** Invokes backend services or communicates with the running Craftoria gateway (`H3`), outputting human-readable or JSON-formatted results.
- **User:** Runs CLI commands locally or inside Docker containers for setup, diagnostics, task execution, and backup/restore.

**System Relationship:**
Built with `Clap` (`Section 2.1`); interfaces with `H3` (Gateway), `L5` (Configuration), `K8` (Health Checks), and `M9` (Backup & Restore).

**Important Constraints:**
- CLI must respect the same permission profiles (`I1`) and secret protections (`I4`) as the Web UI.

---

#### L5 — Configuration System

**Category:** Extensibility & Developer Platform

**Definition:**
Centralized, layered configuration management using TOML and Figment (`Section 2.1`), environment variables, and persisted `settings` in SQLite (`Section 5.2`).

**Purpose:**
Provides clean, predictable configuration across local development, desktop usage, and Docker Compose self-hosted deployments.

**Expected Behavior:**
- **System:** Loads defaults, TOML config files, env overrides, and runtime settings with strict schema validation and clear startup error messages on invalid config.
- **User:** Edits TOML/env files for deployment settings and adjusts runtime preferences in the Control Dashboard (`Section 7.3`).

**System Relationship:**
Configures all domains (`A6`, `F1`–`F9`, `G1`, `H3`, `I1`–`I9`, `Section 12.4`).

**Important Constraints:**
- Secrets must **not** live in plaintext configuration files when `I4` (Secret Management) is required (`Section 12.3`).

---

#### L6 — Import & Export

**Category:** Extensibility & Developer Platform

**Definition:**
Portable import and export of Craftoria definitions—such as agent configurations, roles, skills (`C1`), workflow pipelines (`M6`), and non-secret settings.

**Purpose:**
Enables sharing workflows, migrating setups between local and cloud instances, and version-controlling agent configurations.

**Expected Behavior:**
- **System:** Serializes selected resources into versioned, validated portable bundles (JSON/TOML/Markdown) and validates imported bundles against schemas and security checks (`C6`, `I1`–`I3`) before activation.
- **User:** Exports/imports agents, skills, or workflows via Dashboard or CLI (`L4`).

**System Relationship:**
Complements `M8` (Data Export) and `M9` (Backup & Restore); integrates with `C5`–`C6` (Skills) and `M6` (Workflows).

**Important Constraints:**
- Imported resources must never auto-enable elevated permissions or embed plaintext secrets (`I4`, `Section 6.3`).

---

#### L7 — Extension SDK

**Category:** Extensibility & Developer Platform

**Definition:**
Developer-facing contracts, traits/types, schema helpers, and documentation (`Section 13.2`) for building compatible Craftoria plugins (`L1`), custom tools (`D8`), and custom provider adapters (`L2`).

**Purpose:**
Lowers the barrier for contributors and power users to extend Craftoria safely while adhering to architectural and security boundaries.

**Expected Behavior:**
- **System:** Provides versioned interface definitions, validation utilities, and test harnesses aligned with `D1` (Tool Registry) and `L1` (Plugin System).
- **User/Developer:** Uses the SDK and developer docs (`Section 13.2`) to author, test, and package extensions.

**System Relationship:**
Supports `D8` (Custom Tools), `L1` (Plugin System), and `L2` (Provider Adapters).

**Important Constraints:**
- Extensions built with the SDK remain subject to `I1`–`I3` (Permissions & Approvals) and `I5` (Sandbox Execution).

---

### M. Additional Agent Capabilities

#### M1 — Self-Learning Skills

**Category:** Additional Agent Capabilities

**Definition:**
Capability for an agent to recognize recurring task patterns or successful procedures and draft a proposed `SKILL.md` (`C1`) skill for future reuse.

**Purpose:**
Improves long-term efficiency by turning repeated manual instructions into reusable, reviewable skills.

**Expected Behavior:**
- **System:** Generates a candidate skill draft, runs `C6` (Skill Validation), creates an explicit approval request (`I3`), and keeps the skill inactive until the user reviews and approves it.
- **User:** Receives a suggestion (e.g., *"Save this workflow as a reusable skill?"*), inspects the generated `SKILL.md` and requested permissions, and approves, edits, or rejects it.

**System Relationship:**
Builds on `C1` (`SKILL.md` Standard), `C5` (Skill Management), `C6` (Skill Validation), and `I3` (Approval System).

**Important Constraints:**
- **Mandatory human approval:** Proposed skills must be validated and approved before activation.
- The agent must **never** silently grant itself new permissions or auto-activate unapproved skills.

---

#### M2 — Goal Management

**Category:** Additional Agent Capabilities

**Definition:**
High-level objective tracking that lets users define multi-session or long-horizon goals which agents decompose into linked tasks, milestones, and progress updates.

**Purpose:**
Bridges broad user objectives ("migrate service X to Rust") and concrete, trackable execution tasks.

**Expected Behavior:**
- **System:** Stores goals, links child tasks/workflows, updates goal completion status as child tasks finish, and optionally surfaces progress in `F6` (Heartbeat) or Dashboard.
- **User:** Creates goals, reviews decomposed task lists, adjusts priorities, and tracks overall progress.

**System Relationship:**
Connects to `A2` (Multi-Step Reasoning), `A1` tasks (`K7`), `F6` (Heartbeat), and `M6` (Workflow Pipelines).

**Important Constraints:**
- Goal progress is derived from real backend task states (`K7`), not world quests (`W21`).

---

#### M3 — Human-in-the-Loop / Clarify

**Category:** Additional Agent Capabilities

**Definition:**
Structured pause state (`WAITING_FOR_INPUT`, `Section 4.2`) allowing an agent to ask the user clarifying questions, request missing parameters, or ask for a decision when ambiguity or risk prevents safe autonomous continuation.

**Purpose:**
Prevents wasted compute and wrong assumptions when requirements are underspecified.

**Expected Behavior:**
- **System:** Transitions task to `WAITING_FOR_INPUT`, persists the question payload, emits `H8` (Notifications), and resumes `RUNNING` once the user responds via Chat, Dashboard, Quick Control, or messaging channels.
- **User:** Answers the agent's question or selects from proposed options, immediately unblocking execution.

**System Relationship:**
Uses `Section 4.2` (`WAITING_FOR_INPUT`), `H2` (Chat), `H8` (Notifications), and `H9` (Multi-Channel Sessions).

**Important Constraints:**
- Distinct from `I3` (Approval System): `M3` resolves ambiguity/missing input, whereas `I3` gates risky/restricted operations.

---

#### M4 — Session Steering

**Category:** Additional Agent Capabilities

**Definition:**
Live user intervention controls allowing the user to redirect, inject new instructions into, pause (`F9`), or cancel an actively running session/task without restarting from scratch.

**Purpose:**
Keeps the user in control when an agent's live output (`A8`) or tool path (`A1`) drifts from intent.

**Expected Behavior:**
- **System:** Accepts steering commands (redirect message, pause, resume, cancel) via `H3`/`H4`, cleanly interrupts or updates the active Tokio task/loop at the next safe boundary, and records the intervention in `A10` / `K7`.
- **User:** Sends a correction mid-run or clicks Pause/Cancel in Quick Control (`Section 7.2`), Chat, or Dashboard.

**System Relationship:**
Integrates with `A1`, `A8` (Response Streaming), `E7` (Agent Lifecycle), `F9` (Pause & Resume), and `D4` (Process Management).

**Important Constraints:**
- Cancellation must cleanly terminate spawned subagents (`E9`) and child processes (`D4`).

---

#### M5 — Batch Execution

**Category:** Additional Agent Capabilities

**Definition:**
Execution of a collection of related inputs or tasks as a managed batch job, tracking per-item status (pending, running, succeeded, failed) alongside overall batch progress.

**Purpose:**
Automates repetitive multi-item workloads (e.g., summarizing 50 files, analyzing a list of URLs, running checks across multiple repos).

**Expected Behavior:**
- **System:** Enqueues batch items, processes them with bounded concurrency (`E2`), applies per-item retry policies (`F8`) without letting one item failure crash the whole batch, and aggregates results.
- **User:** Submits batch inputs, monitors progress bars/counts in Dashboard, and downloads partial or complete results.

**System Relationship:**
Uses `E2` (Parallel Execution), `F3` (Background Tasks), `F8` (Retry Mechanism), `K5` (Token & Cost Tracking), and `W42` (Compute Budget).

**Important Constraints:**
- Must enforce `W42` (Compute Budget) and provider rate limits (`Section 4.3`).

---

#### M6 — Workflow Pipelines

**Category:** Additional Agent Capabilities

**Definition:**
User-defined multi-step workflows (`workflows` entity) chaining tasks, agents, tools, conditional branches, and approval gates into repeatable execution pipelines.

**Purpose:**
Enables deterministic orchestration of complex, multi-stage processes that go beyond ad-hoc single-agent prompting.

**Expected Behavior:**
- **System:** Validates workflow DAG/step definitions, executes steps sequentially or in parallel (`E2`), passes outputs between steps, persists state (`K7`), and supports `F1` (Cron) / `F4` (Event Hooks) / `F5` (Webhooks) triggers.
- **User:** Builds, edits, triggers, and monitors workflows in the Control Dashboard (`Section 7.3`).

**System Relationship:**
Stored in `workflows`; orchestrates `A1`, `E1`, `D1`, `F1`–`F9`, and `I3` (Approval System); exportable via `L6`.

**Important Constraints:**
- Every step in a pipeline remains subject to its agent's permission profile (`I1`) and approval gates (`I3`).

---

#### M7 — Tool Schema Discovery

**Category:** Additional Agent Capabilities

**Definition:**
Dynamic inspection of a tool's input/output JSON schema, parameter constraints, description, and risk metadata at runtime.

**Purpose:**
Allows agents and the runtime to understand newly registered custom tools (`D8`), MCP tools (`D7`), or plugin tools (`L1`) without hardcoded integration logic.

**Expected Behavior:**
- **System:** Exposes tool schemas from `D1` (Tool Registry) in normalized format for model tool-calling (`A3`) and validates arguments against the schema prior to execution.
- **User:** Inspects tool parameter schemas and requirements in the Control Dashboard.

**System Relationship:**
Pairs with `D1` (Tool Registry), `D10` (Tool Discovery), `D7` (MCP Integration), and `A3` (Tool Calling).

**Important Constraints:**
- Schema discovery must only expose schemas for tools the requesting agent is permitted to access (`D9`).

---

#### M8 — Data Export

**Category:** Additional Agent Capabilities

**Definition:**
Export of Craftoria records—conversation histories (`A10`), task logs (`K7`), tool execution logs (`D11`), memories (`B1`), token/cost reports (`K5`), and audit logs (`I7`)—in documented, machine-readable formats (e.g., JSON, CSV, Markdown).

**Purpose:**
Prevents data lock-in and supports external reporting, archiving, and compliance auditing.

**Expected Behavior:**
- **System:** Queries scoped records from SQLite, applies secret redaction (`I4`), and generates downloadable export files or CLI output.
- **User:** Selects data scope and format in Dashboard or CLI (`L4`) to download records.

**System Relationship:**
Reads across `A10`, `B1`, `D11`, `I7`, `K5`, and `K7`; enforces `I4` (Secret Management).

**Important Constraints:**
- Exported data must **never** include unredacted secrets (`I4`).

---

#### M9 — Backup & Restore

**Category:** Additional Agent Capabilities

**Definition:**
Transaction-safe backup creation and verified restoration covering SQLite database, workspaces, artifacts, configuration, user-managed skills, and important application metadata (`Section 5.1`, `Section 12.3`).

**Purpose:**
Protects against data loss, hardware failure, and botched upgrades in both local and self-hosted cloud deployments (`Section 12.4`).

**Expected Behavior:**
- **System:** Creates consistent SQLite backups safe against active WAL transactions (`Section 5.1`), bundles workspace/artifacts/config/skills, verifies integrity checksums, and supports tested restore procedures.
- **User:** Triggers manual or scheduled backups and restores from backup archives via CLI (`L4`) or Dashboard.

**System Relationship:**
Covers `Section 5.1` (SQLite), `G1` (Workspaces), `G5` (Artifacts), `C5` (User-managed skills), and `L5` (Config); interacts with `I4` (Secret Management).

**Important Constraints:**
- **WAL is not a backup** (`Section 5.1`); backups must use transaction-safe SQLite backup APIs.
- **Secrets must be handled separately** and must never be stored in plaintext inside unencrypted backups (`Section 12.3`).

---

# PART II — WORLD FEATURES (42)

## 6. World Features

The 42 World Features define Craftoria's interactive 2D pixel-art presentation and simulation layer. They are unified within a single Hybrid Open World experience—not 42 separate mini-games—and remain strictly decoupled from Agent Domain truth.

---

### A. World Structure & Environment

#### W1 — Biome

**Category:** World Structure & Environment

**Definition:**
A distinct environmental region in the world featuring its own terrain tiles, flora, resources, wildlife, weather profile, audio ambience, and visual identity. Craftoria plans **8 biomes**: `Meadow`, `Forest`, `Coast`, `Swamp`, `Desert`, `Snowfield`, `Enchanted Forest`, and `Volcanic` (`Section 8.1`).

**Purpose:**
Creates rich visual variety, exploration milestones, and progression-linked world discovery without restricting core agent capabilities.

**Expected Behavior:**
- **System:** Streams biome-specific asset bundles (`Section 9.7`), applies biome weather/ambience rules, enforces unlock gates for locked biomes (`Section 10.2`), and updates the HUD biome indicator (`Section 7.4`).
- **User:** Explores distinct regions across the Overworld (`W6`) and unlocks new biomes as world `W30` (Level) / exploration progresses.

**System Relationship:**
Part of `W6` (Overworld); uses `W9` (Environment), `W35` (Tileset), `W28` (Resource), and `W30` (Level).

**Important Constraints:**
- Locked biomes cannot be entered prematurely (`Section 10.2`), but biome locks must **never** restrict agent features (`Section 1.2 #6`).
- `OPEN DECISION`: Final biome unlock level balancing (`Section 8.1`, `Section 15`).

---

#### W2 — Village

**Category:** World Structure & Environment

**Definition:**
A small inhabited settlement (`Section 8.2`) containing friendly NPCs, basic facilities, local resource points, and cozy interaction areas.

**Purpose:**
Provides early-game safe zones, quest givers, and relatable visual anchors in the world.

**Expected Behavior:**
- **System:** Loads village layout (`world_locations`), spawns resident `W11` (NPCs), and exposes basic services (quests, simple shops/crafting).
- **User:** Visits villages while exploring biomes, talks to NPCs, and picks up world quests or supplies.

**System Relationship:**
One of the 10 location types (`Section 8.2`); hosts `W11` (NPC), `W18` (Crafting), and `W21` (Quest).

**Important Constraints:**
- Must remain lightweight for PixiJS rendering (`Section 10.3`).

---

#### W3 — Town

**Category:** World Structure & Environment

**Definition:**
A larger inhabited settlement (`Section 8.2`) offering expanded facilities, merchants, blacksmith/workshop buildings, guilds, and progression-related services.

**Purpose:**
Acts as a regional center for crafting, trading, questing, and organizing agent-linked world structures.

**Expected Behavior:**
- **System:** Manages larger multi-building town layouts, NPC schedules/services, and map pins (`Section 8.6`).
- **User:** Travels to towns for advanced crafting, equipment upgrades, and `W14` (Guild) interactions.

**System Relationship:**
Expands on `W2` (Village); hosts `W11` (NPC), `W14` (Guild), `W18` (Crafting), and `W27` (Equipment).

**Important Constraints:**
- Town services belong to World/Progression domains and must never gate core AI agent tools.

---

#### W4 — Cave

**Category:** World Structure & Environment

**Definition:**
An underground exploration sub-area (`Section 8.1–8.2`) containing mineral veins, rocks, hidden passages, underground creatures, and discoveries.

**Purpose:**
Provides dedicated spaces for `W20` (Mining) and underground `W24` (Exploration).

**Expected Behavior:**
- **System:** Transitions the player from an Overworld cave entrance into an isolated cave sub-area (`Section 8.1`), adjusting lighting/ambience and spawning `W20` mining nodes and encounters.
- **User:** Enters caves to mine ores, gather rare minerals, and uncover hidden routes.

**System Relationship:**
Sub-area under Hybrid Open World (`Section 8.1`); connects to `W20` (Mining), `W28` (Resource), and `W23` (Combat).

**Important Constraints:**
- Transitioning into/out of sub-areas must preserve player coordinates and never interrupt background agent tasks.

---

#### W5 — Dungeon

**Category:** World Structure & Environment

**Definition:**
A structured challenge sub-area (`Section 8.1–8.2`) containing multi-room encounters, obstacles, objectives, and rewards. In agent visualization, a Dungeon can represent a complex, multi-stage agent task (`W39`).

**Purpose:**
Visualizes intricate, multi-step agent executions as an engaging adventure space while also supporting optional world challenges.

**Expected Behavior:**
- **System:** Instantiates dungeon sub-area layouts; when mapped to an agent task (`W39`), translates backend `task_events` (stages, subagent work, errors) into dungeon room/objective state without letting dungeon combat decide backend task outcomes.
- **User:** Explores dungeons for world rewards or watches/inspects multi-stage agent tasks represented as dungeon progression.

**System Relationship:**
Maps to `W39` (Complex Task Execution), `W12` (Boss), `W22` (Loot), and `W23` (Combat).

**Important Constraints:**
- World dungeon failure or player defeat must **never** fail or cancel the underlying backend agent task (`Section 2.3`).

---

#### W6 — Overworld

**Category:** World Structure & Environment

**Definition:**
The primary connected 2D world map (`Section 8.1`) linking Craftoria's 8 biomes, settlements (`W2`, `W3`, `W8`), landmarks, and entrances to sub-areas (`W4`, `W5`, `W7`).

**Purpose:**
Provides spatial continuity and a persistent home world for exploration, agent visualization, and world activities.

**Expected Behavior:**
- **System:** Streams visible terrain chunks around the player camera (`Section 10.3`), synchronizes coordinates with the World Map (`Section 8.6`), and persists discovered areas/pins.
- **User:** Walks freely across connected biomes, discovers locations, and navigates between workspaces and settlements.

**System Relationship:**
Contains `W1` (Biome), `W2`–`W3` (Settlements), `W8` (Hub), and `W10` (Procedural Generation); rendered with `W35` (Tileset).

**Important Constraints:**
- Must avoid full-world rendering; use viewport culling and chunk/bundle streaming (`Section 10.3`).
- `OPEN DECISION`: Final world map scale and generation parameters (`Section 15`).

---

#### W7 — Secret Area

**Category:** World Structure & Environment

**Definition:**
A hidden or hard-to-reach location (`Section 8.1–8.2`) discovered only through active `W24` (Exploration), containing rare resources, lore, or unique rewards.

**Purpose:**
Rewards curiosity and exploration beyond level-based biome progression (`Section 8.2`).

**Expected Behavior:**
- **System:** Keeps location hidden from fog-of-war/map pins until discovery conditions are met (`Section 8.2`), then records discovery in `world_locations`.
- **User:** Uncovers secret areas off the beaten path and marks them with custom map pins (`Section 8.6`).

**System Relationship:**
Supports `W24` (Exploration), `W22` (Loot), and `Section 8.6` (World Map).

**Important Constraints:**
- Rare/secret locations must be discovered via exploration, not auto-revealed merely because player `W30` (Level) increased (`Section 8.2`).

---

#### W8 — Hub

**Category:** World Structure & Environment

**Definition:**
The central starting/anchor location (`Section 8.2`) where the user accesses core Craftoria world services, views active agents/workspaces (`W41`), and navigates out toward biomes and activities.

**Purpose:**
Serves as the familiar home base connecting the user's AI agent operations with the 2D world.

**Expected Behavior:**
- **System:** Loads the central Hub with clear visual access to `W41` (Workspace) structures, `W14` (Guild)/agent stations, `W38` (Workers), and fast-access points to Quick Control / Dashboard.
- **User:** Starts in or returns to the Hub to inspect active agent work, manage artifacts, or head out into the Overworld.

**System Relationship:**
Connects `W6` (Overworld), `W41` (Workspace), `W38` (Worker), `W40` (Artifact), and `H1` (Web UI).

**Important Constraints:**
- Must remain functional and navigable even when no AI provider is configured (`Section 1.2 #10`).

---

#### W9 — Environment

**Category:** World Structure & Environment

**Definition:**
The dynamic environmental simulation around the player (`Section 8.3`): terrain props, interactive objects, ambient lighting, **7 agreed weather states** (`Clear`, `Cloudy`, `Rain`, `Thunderstorm`, `Snow`, `Fog`, `Heatwave`), and environmental hazards (`Temperature`, weather damage).

**Purpose:**
Makes the 2D world feel alive and cohesive while feeding light, casual survival flavor (`Section 8.4`).

**Expected Behavior:**
- **System:** Updates regional weather states and ambient VFX (`Section 9.3 K`), applies environmental effects to the player character (mitigated by `W27` Equipment), and never introduces seasonal cycles (`Section 8.3`).
- **User:** Experiences changing weather and biome atmospheres as they move through the world.

**System Relationship:**
Interacts with `W1` (Biome), `W25` (Day-Night Cycle), `W27` (Equipment), and `W31` (HP).

**Important Constraints:**
- **No seasonal cycle** (`Section 8.3`).
- Environmental hazards affect only the world character, never agent execution (`Section 1.2 #7`).

---

#### W10 — Procedural Generation

**Category:** World Structure & Environment

**Definition:**
Algorithmic generation of terrain details, resource node placements, flora, wildlife spawns, and eligible sub-area layouts while maintaining valid pathfinding and world consistency (`Section 8.3`).

**Purpose:**
Populates a large Hybrid Open World with varied, replayable environments without hand-authoring every single tile.

**Expected Behavior:**
- **System:** Uses deterministic/seeded generation (`PROPOSED`: seed + persisted deltas in `world_state`) so generated terrain, collision (`W16`), and navigation (`W15`) remain consistent across reloads and match World Map coordinates (`Section 8.6`).
- **User:** Explores natural-looking biomes, resource clusters, and caves with consistent map coordinates.

**System Relationship:**
Generates content for `W1` (Biome), `W6` (Overworld), `W4`–`W5` (Caves/Dungeons), and `W28` (Resource); respects `W15` (Pathfinding).

**Important Constraints:**
- `OPEN DECISION`: Final world map scale, generation parameters, and procedural-vs-authored persistence strategy (`Section 15`).

---

### B. Characters & World Entities

#### W11 — NPC

**Category:** Characters & World Entities

**Definition:**
Non-player characters (`Section 8.3`, `Section 9.3 E`)—such as villagers, merchants, farmers, blacksmiths, and guild NPCs—that inhabit settlements and the world.

**Purpose:**
Populates the world with life, quests, shops, and world-side services.

**Expected Behavior:**
- **System:** Runs lightweight NPC behaviors/schedules, dialogue/interaction prompts, and merchant/quest interfaces within `world_entities`.
- **User:** Talks to NPCs, trades world items, and accepts world quests (`W21`).

**System Relationship:**
Resides in `W2` (Village), `W3` (Town), `W8` (Hub); uses `W15` (Pathfinding), `W21` (Quest), and `W34` (Spritesheet).

**Important Constraints:**
- `OPEN DECISION`: NPC behavior complexity (`Section 15`).
- Distinct from `W13` (Subagent) and `W38` (Worker): ordinary NPCs are world inhabitants, not AI agent workers.

---

#### W12 — Boss

**Category:** Characters & World Entities

**Definition:**
A major hostile encounter or milestone entity (`Section 8.2`, `Section 9.3 H`: Dungeon boss, Regional boss). In agent visualization, a Boss can symbolize a particularly difficult task or major execution milestone.

**Purpose:**
Provides dramatic milestone encounters in world exploration and optional visual metaphor for major agent challenges.

**Expected Behavior:**
- **System:** Spawns in `Boss Arena` (`Section 8.2`) or `W5` (Dungeon). When linked to an agent milestone, visual boss health/state reflects backend task progress events via the World Event Adapter.
- **User:** Engages bosses in world combat (`W23`) or observes major agent milestones visualized as boss encounters.

**System Relationship:**
Linked to `W5` (Dungeon), `W23` (Combat), `W22` (Loot), and `W39` (Complex Task Execution).

**Important Constraints:**
- Boss representation must **reflect** actual task state rather than **determine** task success (`Section 2.3`).

---

#### W13 — Subagent

**Category:** Characters & World Entities

**Definition:**
The visual, in-world character representation of an active backend subagent (`E1`) spawned to handle a delegated task.

**Purpose:**
Makes multi-agent delegation (`E1`–`E2`) immediately visible and intuitive inside World View.

**Expected Behavior:**
- **System:** World Event Adapter listens to `subagent_runs` lifecycle events (`E7`) and spawns/animates a corresponding Subagent entity in World View (e.g., walking to a `W41` Workspace station, performing work animations, returning with results).
- **User:** Clicks on an in-world Subagent character to inspect its role, live status, and task details in text form (`Section 7.5`).

**System Relationship:**
Visualizes `E1` (Subagent Delegation), `E2` (Parallel Execution), and `E7` (Agent Lifecycle) via the World Event Adapter (`Section 2.4`).

**Important Constraints:**
- Entity animations must never block or alter backend subagent execution (`Section 2.3`).
- Active entity count must be bounded for performance (`Section 10.3`).

---

#### W14 — Guild

**Category:** Characters & World Entities

**Definition:**
A world organization/facility (`Section 9.3 D`: Guild hall, Guild NPC) representing agent groups, specialized `E4` (Agent Roles), task boards, and coordinated multi-agent activities.

**Purpose:**
Gives users an in-world metaphor for browsing agent roles, delegating tasks, and viewing coordinated multi-agent activity.

**Expected Behavior:**
- **System:** Links Guild Hall interactions in World View to agent roster/role views (`E4`, `E5`) and world quests (`W21`).
- **User:** Visits the Guild in `W8` (Hub) or `W3` (Town) to inspect available agent roles or pick up tasks/quests.

**System Relationship:**
Visualizes `E4` (Agent Roles) and `E5` (Agent Registry); connects to `W11` (NPC), `W13` (Subagent), and `W21` (Quest).

**Important Constraints:**
- Users must still be able to manage all agents and roles directly from Control Dashboard without visiting the Guild (`Section 7.5`).

---

#### W15 — Pathfinding

**Category:** Characters & World Entities

**Definition:**
Navigation algorithms that compute valid, obstacle-free movement paths across tiles and sub-areas for NPCs, animals, enemies, subagents, and workers (`Section 8.3`).

**Purpose:**
Ensures world entities move naturally around trees, buildings, cliffs, water, and fences instead of getting stuck or clipping through walls.

**Expected Behavior:**
- **System:** Queries walkability/collision grids (`W16`) and computes routes efficiently within frame/tick budgets.
- **User:** Watches NPCs, creatures, and agent workers navigate smoothly around world geometry.

**System Relationship:**
Depends on `W16` (Hitbox) and `W10` (Procedural Generation); used by `W11` (NPC), `W13` (Subagent), and `W38` (Worker).

**Important Constraints:**
- Pathfinding CPU cost must be bounded so it never degrades low-end devices (`Section 10.3`).

---

#### W16 — Hitbox

**Category:** Characters & World Entities

**Definition:**
Geometric collision and interaction boundaries (`Section 8.3`) assigned to characters, creatures, buildings, trees, rocks, projectiles, and interactive world objects.

**Purpose:**
Enforces physical movement boundaries, interaction ranges, and combat hit detection in the 2D world.

**Expected Behavior:**
- **System:** Evaluates bounding boxes/colliders for movement blocking, interaction triggers (e.g., opening a door, mining a rock, clicking an agent), and `W23` (Combat) hits.
- **User:** Experiences crisp, predictable movement collision and interaction prompts (`Section 9.3 J`).

**System Relationship:**
Supports `W15` (Pathfinding), `W23` (Combat), and `W19`–`W20` (Gathering/Mining).

**Important Constraints:**
- Hitbox geometry must align with visual sprite/tile dimensions (`Section 9.2`).

---

### C. Gameplay & World Activities

#### W17 — Farming

**Category:** Gameplay & World Activities

**Definition:**
World gameplay activity allowing the player to till soil, plant seeds, water crops, tend growth stages, and harvest farmable produce (`Section 8.3`, `Section 9.3 B, I`).

**Purpose:**
Provides cozy, Stardew-inspired world engagement, food/crafting supplies, and progression XP.

**Expected Behavior:**
- **System:** Tracks soil state, seed type, watering, and growth progression over time (`W36`), yielding items into `W26` (Inventory) on harvest.
- **User:** Uses farming tools (hoe, watering can, seeds) on farmable plots near the Hub/Farmhouse.

**System Relationship:**
Powered by `W36` (Farming Simulator); uses `W26` (Inventory), `W27` (Equipment/Tools), and `W28` (Resource).

**Important Constraints:**
- Purely a world activity; farming never blocks or gates AI agent features (`Section 1.2 #6`).

---

#### W18 — Crafting

**Category:** Gameplay & World Activities

**Definition:**
Combining gathered or mined world materials (`W28`) at crafting stations (`Section 9.3 I`) to produce tools, equipment (`W27`), consumables (food/potions), and world items.

**Purpose:**
Connects resource gathering, farming, and mining into tangible world progression and survival support.

**Expected Behavior:**
- **System:** Validates recipe ingredients against `W26` (Inventory), deducts materials transactionally, adds crafted items to inventory, and grants `W29` (XP) if eligible.
- **User:** Interacts with workbenches/blacksmith/crafting stations to craft gear and supplies.

**System Relationship:**
Consumes `W28` (Resource) from `W26` (Inventory); produces `W27` (Equipment) and consumables.

**Important Constraints:**
- World crafting items are separate from `G5` (Agent Artifacts) unless an explicit visual link is intended.

---

#### W19 — Gathering

**Category:** Gameplay & World Activities

**Definition:**
Collecting surface environmental resources—such as wood, branches, fiber, mushrooms, berries, flowers, and loose stones—from the Overworld (`Section 8.3`, `Section 9.3 B–C`).

**Purpose:**
Supplies foundational materials for `W18` (Crafting), survival recovery, and world quests.

**Expected Behavior:**
- **System:** Handles resource node interaction (`W16`), plays gather/chop animations (`Section 9.3 F`), spawns particles/audio, adds items to `W26` (Inventory), and schedules node respawn (`Section 8.3`).
- **User:** Approaches trees, bushes, or collectibles and presses interact/use tool to gather materials.

**System Relationship:**
Uses `W28` (Resource), `W26` (Inventory), and `W16` (Hitbox).

**Important Constraints:**
- Resource respawn and inventory updates must persist cleanly across restarts.

---

#### W20 — Mining

**Category:** Gameplay & World Activities

**Definition:**
Extracting stone, coal, iron, copper, gold, rare minerals, and crystals from rock/ore deposits in `W4` (Caves), `Mine` locations, and rocky outcrops (`Section 8.2–8.3`, `Section 9.3 C`).

**Purpose:**
Provides higher-tier materials for `W18` (Crafting) and `W27` (Equipment) upgrades.

**Expected Behavior:**
- **System:** Checks equipped pickaxe/tool tier (`W27`), applies mining progress/stamina cost, drops `W28` (Resource) into `W26` (Inventory), and triggers mining VFX/audio.
- **User:** Explores mines and caves to break ore veins and collect minerals.

**System Relationship:**
Connects `W4` (Cave), `W27` (Equipment), `W28` (Resource), and `W26` (Inventory).

**Important Constraints:**
- Mining stamina or tool limits affect only world gameplay, never agent compute.

---

#### W21 — Quest

**Category:** Gameplay & World Activities

**Definition:**
Structured objectives (`quests` entity) with requirements, progress tracking, map markers (`Section 8.6`), and rewards (`W29` XP, items, unlocks). Quests can be **World Quests** (exploration/gathering/NPC) or **Agent-Linked Quests** (visualizing real agent tasks).

**Purpose:**
Guides user engagement and bridges everyday agent tasks with Craftoria's RPG-like world loop.

**Expected Behavior:**
- **System:** Tracks quest state in SQLite; for agent-linked quests, updates quest progress strictly from backend `task_events` (`Section 2.4`), ensuring idempotent reward delivery (`Section 5.4`, `Section 10.2`).
- **User:** Views active quests in the World HUD (`Section 7.4`) and Map (`Section 8.6`), and claims rewards upon completion.

**System Relationship:**
Connects `W11` (NPC), `W22` (Loot), `W29` (XP), and `K7` (Persistent Task State via World Event Adapter).

**Important Constraints:**
- World quests and real agent tasks must remain **clearly distinguishable** (`Part II C W21`).
- Duplicate events must never grant duplicate quest rewards (`Section 5.4`, `Section 10.2`).

---

#### W22 — Loot

**Category:** Gameplay & World Activities

**Definition:**
Items, materials, equipment, or rewards dropped by defeated enemies/bosses, chests, or completed quests (`Section 8.3`, `Section 9.3 I`). When linked to an agent task, Loot can visually represent delivered `G5` / `W40` task outputs.

**Purpose:**
Makes task completion and world encounters rewarding and visually tangible.

**Expected Behavior:**
- **System:** Spawns loot drops or reward chests; world loot goes to `W26` (Inventory), while agent-output loot links directly to the real `artifacts` record (`G5`, `W40`).
- **User:** Collects loot in-world and can immediately open/download any linked agent deliverable.

**System Relationship:**
Connects `W23` (Combat), `W21` (Quest), `W26` (Inventory), and `W40` (Artifact).

**Important Constraints:**
- Agent deliverables must remain accessible in the Dashboard (`G5`) even if the user never picks up the visual loot in World View (`Section 1.2 #4–5`).

---

#### W23 — Combat

**Category:** Gameplay & World Activities

**Definition:**
Real-time 2D top-down combat system (`Section 8.3`) for encounters between the player character and hostile monsters/bosses (`Section 9.3 H`), using weapons/shields/abilities (`W27`, `W32`).

**Purpose:**
Adds optional adventure and challenge to `W5` (Dungeons), `W4` (Caves), and dangerous biomes (`Section 8.1`).

**Expected Behavior:**
- **System:** Evaluates attack hitboxes (`W16`), damage, `W31` (HP), status effects (`Section 8.4`), enemy AI, and defeat/recovery rules (casual difficulty: **no permadeath, no full inventory loss**, `Section 8.4`).
- **User:** Fights monsters and bosses using equipped gear and abilities.

**System Relationship:**
Uses `W16` (Hitbox), `W27` (Equipment), `W31` (HP), `W32` (Mana), and `W22` (Loot).

**Important Constraints:**
- Combat is **strictly isolated** from agent execution; losing a fight never interrupts, fails, or alters backend agent tasks (`Section 1.2 #7`, `Section 8.4`).

---

#### W24 — Exploration

**Category:** Gameplay & World Activities

**Definition:**
Discovering new regions, clearing fog of war on the World Map (`Section 8.6`), finding rare locations (`W7`), and charting points of interest with persistent custom map pins (`Section 8.6`, `Section 10.2`).

**Purpose:**
Encourages roaming across the 8 biomes and rewards discovery with map completion, `W29` (XP), and `W7` (Secret Areas).

**Expected Behavior:**
- **System:** Reveals fog-of-war tiles as the player moves, unlocks discovered `world_locations` pins, and persists `custom_map_pins` (with categories and notes) in SQLite.
- **User:** Explores the Overworld and sub-areas, opens the World Map to inspect biome boundaries/pins, and places custom pins.

**System Relationship:**
Integrates with `W1` (Biome), `W6` (Overworld), `W7` (Secret Area), and `Section 8.6` (World Map).

**Important Constraints:**
- Custom pins and discovered map state must survive restarts (`Section 8.6`, `Section 10.2`).

---

### D. Simulation & Player Systems

#### W25 — Day-Night Cycle

**Category:** Simulation & Player Systems

**Definition:**
Continuous progression of world time across day, dusk, night, and dawn (`Section 8.3`), altering ambient lighting, atmosphere, and potentially NPC schedules or nocturnal creature spawns.

**Purpose:**
Enhances world immersion and pacing in the cozy 2D simulation.

**Expected Behavior:**
- **System:** Advances world clock in `world_state`, updates PixiJS lighting/tint shaders smoothly, and notifies time-sensitive world entities.
- **User:** Sees the world transition naturally between day and night while working or exploring.

**System Relationship:**
Part of `W9` (Environment); affects `W11` (NPC) and `W23` (Combat spawns).

**Important Constraints:**
- Day-night time must never pause or throttle AI agent tasks, cron jobs (`F1`), or background execution (`F3`).

---

#### W26 — Inventory

**Category:** Simulation & Player Systems

**Definition:**
Persistent player storage (`inventory` entity, `Section 5.2`) holding collected world resources, seeds, food, potions, tools, equipment, and quest items (`Section 9.3 I`).

**Purpose:**
Supports all item-based world activities (`W17`–`W23`, `W27`).

**Expected Behavior:**
- **System:** Manages item stacks, categories, capacity/slot rules, and transactional add/remove/equip operations in SQLite.
- **User:** Opens Inventory via the World HUD shortcut (`Section 7.4`) to inspect, organize, use, or equip items.

**System Relationship:**
Fed by `W17`–`W20` and `W22`; used by `W18` (Crafting) and `W27` (Equipment).

**Important Constraints:**
- Casual survival rule: player defeat must **never** wipe the entire inventory (`Section 8.4`).

---

#### W27 — Equipment

**Category:** Simulation & Player Systems

**Definition:**
Equippable gear slots (`Section 9.3 I`: pickaxe, axe, hoe, watering can, fishing rod, sword, shield, armor, helmet, boots, accessories) that grant world utility, combat stats, and environmental/temperature resistance (`Section 8.4`).

**Purpose:**
Enables specialized world interactions (mining, farming, combat) and helps players handle harsher biomes (e.g., `Snowfield`, `Volcanic`).

**Expected Behavior:**
- **System:** Tracks equipped items in `player_state` / `inventory`, applies stat and resistance modifiers (`Section 8.4`), and reflects active tool/gear visuals where supported.
- **User:** Equips tools and armor from `W26` (Inventory) to mine harder ores, fight bosses, or resist extreme biome temperatures.

**System Relationship:**
Interacts with `W26` (Inventory), `W18` (Crafting), `W20` (Mining), `W23` (Combat), and `W9` (Environment).

**Important Constraints:**
- Equipment stats apply strictly to world simulation and never affect AI agent performance or permissions.

---

#### W28 — Resource

**Category:** Simulation & Player Systems

**Definition:**
World-domain raw and processed materials (`Section 9.3 C, I`: wood, stone, ores, coal, iron, copper, gold, crystals, fiber, seeds, food) used across gathering, mining, farming, and crafting.

**Purpose:**
Forms the material economy of Craftoria's 2D world simulation.

**Expected Behavior:**
- **System:** Defines resource item types, stack rules, biome spawn tables, and crafting recipes.
- **User:** Collects, stores, and consumes resources in world activities.

**System Relationship:**
Used by `W17` (Farming), `W18` (Crafting), `W19` (Gathering), `W20` (Mining), and `W26` (Inventory).

**Important Constraints:**
- World resources are distinct from `W42` (Compute Budget) and AI tokens.

---

#### W29 — XP

**Category:** Simulation & Player Systems

**Definition:**
Player experience points (`progression` entity, `Section 5.2`) earned from eligible world activities, quests, exploration, and optional progression rewards (`Section 2.4`, `Section 8.5`).

**Purpose:**
Rewards player engagement in the world and drives `W30` (Level) progression.

**Expected Behavior:**
- **System:** Owned by Progression Domain (`Section 5.3`); awards XP idempotently (never twice for the same event, `Section 5.4`, `Section 10.2`) and triggers level-up VFX/notifications when thresholds are crossed.
- **User:** Sees XP bar progress in the World HUD (`Section 9.3 J`).

**System Relationship:**
Feeds `W30` (Level); receives optional reward events from `W21` (Quest) and `Section 2.4` (Task Completion).

**Important Constraints:**
- **Strictly separate** from agent execution progress, model training, or token usage (`Section 8.5`, `Part III 3.3 #7`).
- Duplicate backend events must never grant duplicate XP (`Section 5.4`, `Section 10.2`).

---

#### W30 — Level

**Category:** Simulation & Player Systems

**Definition:**
The player character's world progression rank derived from `W29` (XP), governing access to selected higher-tier world biomes (`Section 8.1`), cosmetics, world skills, and optional world features (`Section 8.5`).

**Purpose:**
Gives the 2D world a satisfying sense of long-term progression and exploration pacing.

**Expected Behavior:**
- **System:** Computes level from `progression` XP, unlocks eligible world biomes/skills/cosmetics (`Section 8.5`), and updates the HUD level indicator.
- **User:** Levels up over time, unlocking new biomes (up to `Volcanic` in the proposed Lv 1–15 table, `Section 8.1`) and optional world perks.

**System Relationship:**
Derived from `W29` (XP); gates `W1` (Biome) unlocks (`Section 10.2`) and `Section 8.5` world rewards.

**Important Constraints:**
- **Core agent capabilities must NEVER be locked behind player Level** (`Section 1.2 #6`, `Section 8.5`, `Section 14 #4`).
- `OPEN DECISION`: Final biome level unlock thresholds (`Section 8.1`, `Section 15`).

---

#### W31 — HP

**Category:** Simulation & Player Systems

**Definition:**
The player character's health points (`player_state` entity) within the casual survival and combat systems (`Section 8.4`), alongside Stamina, Temperature, Hunger, and Thirst.

**Purpose:**
Provides light stakes and survival feedback during world exploration and combat.

**Expected Behavior:**
- **System:** Reduces HP on combat hits (`W23`) or environmental hazards (`W9`); restores HP via food, potions, or rest/recovery (`Section 8.4`). On 0 HP, triggers casual recovery (e.g., respawn at Hub/Village) without permadeath or full inventory loss.
- **User:** Monitors HP and survival bars in the World HUD (`Section 7.4`, `Section 9.3 J`).

**System Relationship:**
Interacts with `W23` (Combat), `W9` (Environment), `W27` (Equipment resistance), and `W26` (Inventory consumables).

**Important Constraints:**
- Survival and HP loss must **never** interrupt, pause, or damage real AI agent execution (`Section 1.2 #7`, `Section 8.4`, `Section 14 #6`).

---

### E. Character & Technical Art Systems

#### W32 — Mana

**Category:** Character & Technical Art Systems

**Definition:**
A world-simulation character resource (`player_state`) consumed when casting supported world magic abilities or special skills (`Section 9.3 F: Cast`, `K: Magic effects`).

**Purpose:**
Supports magic/ability mechanics in world combat and exploration.

**Expected Behavior:**
- **System:** Tracks current/max Mana in `player_state`, deducts Mana on ability use, and regenerates/restores it via potions or recovery.
- **User:** Uses world abilities in exploration or combat while managing Mana alongside HP/Stamina.

**System Relationship:**
Used by `W23` (Combat) and world skills (`Section 8.5`).

**Important Constraints:**
- **Mana is strictly a world simulation resource** and must **never** be confused with, coupled to, or used as a proxy for AI tokens, provider quotas, or `W42` (Compute Budget) (`Part II E W32`, `Part III 3.3 #8`).

---

#### W33 — Sprite

**Category:** Character & Technical Art Systems

**Definition:**
Individual 2D pixel-art images (`PNG`, nearest-neighbor filtered, `Section 9.2`) representing characters, props, items, buildings, icons, and UI elements, each registered in the Asset Manifest (`Section 9.4`).

**Purpose:**
Provides crisp, readable, consistent pixel-art visuals across the entire 2D world (`Section 9.1`).

**Expected Behavior:**
- **System:** Loads sprites via PixiJS using bundle-based lazy loading (`Section 9.7`), renders with nearest-neighbor scaling, and handles missing/failed assets gracefully without crashing (`Section 10.2`).
- **User:** Sees clean, consistent top-down pixel art without blurry anti-aliasing.

**System Relationship:**
Foundational visual asset for `W1`–`W41`; governed by `Section 9.2–9.7` (Asset Production Document).

**Important Constraints:**
- Every sprite must pass license verification and technical validation (`Section 9.5–9.6`).
- `OPEN DECISION`: Final tile/sprite resolution (`16×16` vs. `32×32`, `Section 15`).

---

#### W34 — Spritesheet

**Category:** Character & Technical Art Systems

**Definition:**
Packed multi-frame texture images paired with JSON metadata (`Section 9.2`) encoding animation sequences (`Idle`, `Walk`, `Run`, `Interact`, `Gather`, `Chop`, `Mine`, `Farm`, `Craft`, `Attack`, `Hurt`, `Cast`, `Death` per `Section 9.3 F`).

**Purpose:**
Enables smooth character, NPC, animal, monster, and agent-worker animations with low draw-call and memory overhead (`Section 9.1`, `Section 10.3`).

**Expected Behavior:**
- **System:** Parses spritesheet JSON metadata into PixiJS animated sprites, switches animation states based on movement or World Event Adapter signals, and respects user settings to reduce/disable animations (`Section 7.5`).
- **User:** Sees expressive character and agent-worker animations that can be toned down on demand.

**System Relationship:**
Built from `W33` (Sprite); animates `W11`–`W14`, `W23`, and `W38`.

**Important Constraints:**
- Texture atlas dimensions must stay bounded (`Section 10.3`) and pass seam/boundary validation (`Section 9.6`).
- `OPEN DECISION`: Final animation frame standard (`Section 15`).

---

#### W35 — Tileset

**Category:** Character & Technical Art Systems

**Definition:**
Organized collections of seamless pixel-art terrain, path, water, cliff, bridge, transition, and building tiles (`Section 9.3 A, D`) used to assemble Overworld biomes and sub-areas (`Section 9.2`).

**Purpose:**
Allows constructing large, varied 2D maps efficiently from reusable, seamless graphical building blocks (`Section 9.1`).

**Expected Behavior:**
- **System:** Renders visible tile layers in PixiJS with viewport culling (`Section 10.3`), nearest-neighbor filtering, and biome-specific tile bundles (`Section 9.7`).
- **User:** Explores cohesive, seamless environments across all 8 biomes.

**System Relationship:**
Renders `W1` (Biome), `W6` (Overworld), `W2`–`W5`, and `W8` (Hub).

**Important Constraints:**
- Tiles must pass seam, palette, and pixel-density validation (`Section 9.6`).
- `OPEN DECISION`: Final tile size (`16×16` vs. `32×32`) and map data format (`Section 9.2`, `Section 15`).

---

### F. World Experience & Agent Visualization

#### W36 — Farming Simulator

**Category:** World Experience & Agent Visualization

**Definition:**
The underlying time- and state-driven simulation governing crop growth stages, soil hydration, weather effects on crops, and farm resource yields over time (`W17`).

**Purpose:**
Provides persistent, living farm mechanics that progress naturally while the user explores or works with agents.

**Expected Behavior:**
- **System:** Updates crop growth timers/states in `world_state` based on elapsed world/simulation ticks and `W9` (Environment) weather (e.g., rain watering crops, `PROPOSED`), persisting state across restarts.
- **User:** Plants crops, returns later, and harvests mature produce.

**System Relationship:**
Drives `W17` (Farming); reads `W9` (Environment) and `W25` (Day-Night Cycle).

**Important Constraints:**
- Simulation ticks must remain lightweight and never compete with agent execution resources (`Section 10.3`).

---

#### W37 — Automation

**Category:** World Experience & Agent Visualization

**Definition:**
World-side automated processes and visual representations of backend Craftoria automation (`F1`–`F9`, `M6`)—such as automated stations, recurring helper routines, or scheduled world/agent visualizations.

**Purpose:**
Makes invisible background cron jobs, heartbeats, and workflow pipelines tangible in World View.

**Expected Behavior:**
- **System:** When representing real agent automation, synchronizes visual automation indicators/stations strictly with backend `F1`–`F9` and `M6` events via the World Event Adapter.
- **User:** Sees automated stations/workers operating in the world when background schedules or workflows fire, and can click them to inspect real job status.

**System Relationship:**
Visualizes `F1`–`F9` (Automation & Scheduling) and `M6` (Workflow Pipelines); uses `W38` (Worker).

**Important Constraints:**
- Visual world automation must never trigger or claim real backend job success independently of the backend scheduler (`Section 2.3`).

---

#### W38 — Worker

**Category:** World Experience & Agent Visualization

**Definition:**
An active in-world worker entity (`Section 9.3 E`: Worker / Main Agent / Subagent) representing an agent or subagent assigned to an ongoing activity or workspace station.

**Purpose:**
Gives users an immediate visual read on how many agents are active, what they are doing (thinking, coding, researching, waiting for approval), and where they are working.

**Expected Behavior:**
- **System:** Spawns/updates Worker entities in World View in response to backend `Agent` / `Subagent` / `Task` events (`Section 2.4`), animating idle, working, waiting, or completed states and displaying text status on inspection (`Section 7.5`).
- **User:** Watches workers operate at `W41` (Workspace) stations, sees alert indicators when approval (`I3`) or clarification (`M3`) is needed, and clicks a worker to open task details or Quick Control.

**System Relationship:**
Visualizes `A1` (Main Agent), `E1` (Subagent), and `W37` (Automation); operates around `W41` (Workspace).

**Important Constraints:**
- Worker state is purely a projection of backend `K7` / `E7` state; closing World View or interrupting a worker animation never stops the real agent (`Section 1.2 #4`).

---

#### W39 — Complex Task Execution

**Category:** World Experience & Agent Visualization

**Definition:**
Visualizing multi-stage, multi-agent, or long-running backend tasks (`A2`, `E1`, `M6`) as structured world experiences—such as multi-room `W5` (Dungeon) runs, `W12` (Boss) encounters, or coordinated `W14` (Guild)/`W41` (Workspace) operations.

**Purpose:**
Turns opaque, multi-minute autonomous pipelines into understandable, visual stage-by-stage progress.

**Expected Behavior:**
- **System:** World Event Adapter maps backend task stages (`PLANNING`, delegated subagents, tool batches, milestones, completion/failure) to corresponding world objectives/visual stages.
- **User:** Tracks high-level progress of complex tasks visually in World View while retaining full text/log access in the Dashboard (`Section 7.5`).

**System Relationship:**
Maps `A1`–`A2`, `E1`–`E8`, and `M6` (Workflow Pipelines) onto `W5` (Dungeon), `W12` (Boss), `W21` (Quest), and `W38` (Worker).

**Important Constraints:**
- The backend remains 100% responsible for actual execution and completion; world visuals are strictly read-only projections (`Section 2.3`).

---

#### W40 — Artifact

**Category:** World Experience & Agent Visualization

**Definition:**
In-world visual representation of a real deliverable (`G5`: report, code file, document, generated image) produced by an agent task—displayed as a discoverable/collectible object, parcel, or chest/scroll at a `W41` (Workspace) or `W22` (Loot) drop.

**Purpose:**
Connects the satisfaction of finding/collecting items in the 2D world directly to real, useful AI work outputs.

**Expected Behavior:**
- **System:** On `Task Completion` (`Section 2.4`), receives artifact metadata from Artifact Storage (`G5`) and spawns an interactive world marker/object linked by `artifact_id` to the real file.
- **User:** Clicks the in-world Artifact object to preview, open, or download the real file (or accesses it anytime in Control Dashboard -> Artifacts).

**System Relationship:**
Projects `G5` (Artifact Management) into World View; can integrate with `W22` (Loot) and `W41` (Workspace).

**Important Constraints:**
- Real deliverable files live in Artifact Storage (`Section 5.3`), not inside world state; world representation is a pointer/shortcut, never the primary file store.

---

#### W41 — Workspace

**Category:** World Experience & Agent Visualization

**Definition:**
In-world spatial representation (such as a Workshop, Laboratory, Storage building, or Outpost per `Section 9.3 D`) corresponding to a real backend project workspace (`G1`).

**Purpose:**
Gives each of the user's projects a recognizable physical home in the 2D world where its assigned agents (`W38`), artifacts (`W40`), and activity indicators live.

**Expected Behavior:**
- **System:** Maps registered `workspaces` (`G1`) to designated world structures/zones; displays active `W38` (Workers) and `W40` (Artifacts) associated with that workspace and lets users inspect workspace status or switch active workspace.
- **User:** Walks up to a project's Workshop/Laboratory in the Hub/Overworld to see what agents are doing in that codebase or jump straight to that workspace in the Dashboard.

**System Relationship:**
Visualizes `G1` (Workspace Management); hosts `W38` (Worker) and `W40` (Artifact) indicators.

**Important Constraints:**
- Must stay synchronized with real backend `workspaces` (`G1`); deleting a visual building prop must never delete real project files on disk without explicit Dashboard/Workspace confirmation.

---

#### W42 — Compute Budget

**Category:** World Experience & Agent Visualization

**Definition:**
Platform-level tracking and visualization of allocated execution resources for AI operations—such as token limits, provider spend caps, or concurrent execution quotas—sourced from real `K5` (Token & Cost Tracking) and `L5` (Configuration) data.

**Purpose:**
Prevents runaway costs from autonomous loops (`A1`), subagent swarms (`E1`–`E2`), or batch/heartbeat jobs (`M5`, `F6`), while making budget consumption visible in both Dashboard and HUD/Quick Control.

**Expected Behavior:**
- **System:** Tracks actual token/cost consumption (`K5`) against configured limits (`L5`), warns via `H8` (Notifications) near thresholds, and pauses/gates execution if a hard budget cap is reached.
- **User:** Configures token/cost budgets in Control Dashboard and views real remaining budget in Dashboard, Quick Control, or optional HUD indicator.

**System Relationship:**
Driven by `K5` (Token & Cost Tracking), `A6` (Provider Router), and `L5` (Configuration); constrains `A1`, `E2`, `F6`, and `M5`.

**Important Constraints:**
- **Must be strictly separated from `W32` (Mana)** (`Part II F W42`, `Part III 3.3 #8`).
- Must use actual platform usage data (`K5`), never fabricated game numbers.

---

## 7. Agent-World Integration

Craftoria connects real AI agent operations to the 2D pixel-art world through a one-way, event-driven projection layer (**World Event Adapter**, `Section 2.4`). Backend agent execution emits structured events (`Section 5.4`), and the World Event Adapter translates those events into visual states, animations, and world markers without ever feeding world simulation outcomes back into task truth.

### 7.1 Conceptual Mapping Table

The following table defines how Craftoria maps world representations to real platform concepts. These are **visual and experiential metaphors**—they never merge the underlying backend systems or ownership boundaries (`Section 5.3`):

| World Representation | Actual Platform Meaning | Authoritative Owner |
|---|---|---|
| **Quest (`W21`)** | A task or objective (`A1`, `M2`) | Agent Domain (`tasks`) / Progression (`quests`) |
| **Dungeon (`W5`, `W39`)** | A complex, multi-stage task execution (`A2`, `M6`) | Agent Domain (`tasks`, `workflows`) |
| **Boss (`W12`)** | A difficult task or major execution milestone | Agent Domain (`tasks`) |
| **Subagent (`W13`)** | A delegated child agent (`E1`) | Agent Domain (`subagent_runs`) |
| **Worker (`W38`)** | An active agent or worker entity | Agent Domain (`agents`, `tasks`) |
| **Loot (`W22`)** | A reward or task output | World (`inventory`) / Artifact Storage (`artifacts`) |
| **Artifact (`W40`)** | A real generated deliverable (`G5`) | Artifact Storage (`artifacts`) |
| **Workspace (`W41`)** | A real project workspace (`G1`) | Agent/Workspace Domain (`workspaces`) |
| **Automation (`W37`)** | An automated workflow or scheduled operation (`F1`–`F9`, `M6`) | Automation Subsystem (`scheduled_jobs`, `workflows`) |
| **Compute Budget (`W42`)** | Actual execution resource/token/cost allocation (`K5`) | Observability & Config (`K5`, `L5`) |

### 7.2 Mandatory Integration Boundaries

1. **Agent execution is authoritative:** Only the Rust Agent Runtime and SQLite (`tasks`, `task_events`) determine whether a task is `CREATED`, `PLANNING`, `AWAITING_APPROVAL`, `RUNNING`, `PAUSED`, `WAITING_FOR_INPUT`, `COMPLETED`, or `FAILED`.
2. **World simulation reflects backend events:** The World Event Adapter subscribes to backend events (`Section 2.4`, `Section 5.4`) and updates world visuals accordingly.
3. **World animations never determine task success:** A worker animation finishing, failing, or being culled off-screen has zero effect on backend task status.
4. **Background autonomy without World View:** Agents, subagents, cron jobs, and workflows continue executing normally when the user closes World View or uses only the Control Dashboard (`Section 1.2 #4`).
5. **Resource isolation for simulation:** World rendering, pathfinding, and simulation ticks must be throttled/culled (`Section 10.3`) so they never starve Tokio agent workers or saturate WebSocket traffic.
6. **Survival never affects agent tasks:** Player `W31` (HP), hunger, thirst, temperature, or `W23` (Combat) defeat never interrupts, pauses, or fails real agent execution (`Section 1.2 #7`).
7. **Separate progression systems:** Player `W29` (XP) and `W30` (Level) track world progression only and remain strictly separate from agent execution progress.
8. **Mana vs. Compute Budget:** `W32` (Mana) is a world simulation resource for world abilities; `W42` (Compute Budget) tracks real AI token/cost limits (`K5`). They must never be merged or conflated.
9. **No progression gating on core AI features:** World level, biome unlocks, or quests must never lock or restrict core agent capabilities (`Section 1.2 #6`).
10. **Event traceability:** Every visual representation of an agent activity in World View should be traceable via `event_id` / `correlation_id` (`Section 5.4`) to an actual backend system event, and inspectable as plain text (`Section 7.5`).

---

## 8. Feature Count Verification

### 8.1 Category-by-Category Breakdown

| Part / Category | ID Range | Expected Count | Documented Count |
|---|---|---:|---:|
| **Part I — Agent: A. Agent Runtime & Intelligence** | A1–A10 | 10 | 10 |
| **Part I — Agent: B. Memory System** | B1–B6 | 6 | 6 |
| **Part I — Agent: C. Skills System** | C1–C6 | 6 | 6 |
| **Part I — Agent: D. Tool & Integration System** | D1–D11 | 11 | 11 |
| **Part I — Agent: E. Multi-Agent System** | E1–E9 | 9 | 9 |
| **Part I — Agent: F. Automation & Scheduling** | F1–F9 | 9 | 9 |
| **Part I — Agent: G. Workspace & File Operations** | G1–G8 | 8 | 8 |
| **Part I — Agent: H. Communication & Gateway** | H1–H10 | 10 | 10 |
| **Part I — Agent: I. Security & Permissions** | I1–I10 | 10 | 10 |
| **Part I — Agent: J. Multimodal** | J1–J7 | 7 | 7 |
| **Part I — Agent: K. Observability & Reliability** | K1–K9 | 9 | 9 |
| **Part I — Agent: L. Extensibility & Developer Platform** | L1–L7 | 7 | 7 |
| **Part I — Agent: M. Additional Agent Capabilities** | M1–M9 | 9 | 9 |
| **Part II — World: A. World Structure & Environment** | W1–W10 | 10 | 10 |
| **Part II — World: B. Characters & World Entities** | W11–W16 | 6 | 6 |
| **Part II — World: C. Gameplay & World Activities** | W17–W24 | 8 | 8 |
| **Part II — World: D. Simulation & Player Systems** | W25–W31 | 7 | 7 |
| **Part II — World: E. Character & Technical Art Systems** | W32–W35 | 4 | 4 |
| **Part II — World: F. World Experience & Agent Visualization** | W36–W42 | 7 | 7 |

### 8.2 Master Totals

| Scope | Expected Count | Documented Count | Status |
|---|---:|---:|---|
| Agent A–L | 102 | 102 | Verified |
| Additional Agent Features (M1–M9) | 9 | 9 | Verified |
| **Total Agent Features** | **111** | **111** | **Verified** |
| **World Features (W1–W42)** | **42** | **42** | **Verified** |
| **Grand Total** | **153** | **153** | **Verified** |

---

## 9. Implementation Considerations

1. **Modular Monolith Boundaries (`Section 2.2`, `Section 2.5`):** Keep all four domains (`agent`, `world`, `progression`, `api`/presentation) inside the single `craftoria` Rust crate for MVP, communicating via well-defined Rust service traits and internal event contracts (`Section 5.4`). Do not introduce microservices.
2. **SQLite WAL Write Concurrency (`Section 5.1`):** SQLite WAL allows concurrent reads but only one writer at a time. With parallel subagents (`E2`), tool logs (`D11`), task events (`K7`), world state updates, and audit logs (`I7`) running concurrently in Tokio, `PROPOSED`: funnel writes through a dedicated writer actor/queue or short, batched transactions to avoid `SQLITE_BUSY` contention.
3. **Security-First Sequencing (`Section 6.1`, `Section 11`):** Although the roadmap places "Security expansion" in Phase 5, baseline `I1` (Permission Profiles), `I2` (Allow/Deny Lists), `I3` (Approval System), `I4` (Secret Management), and `I6` (Workspace Isolation) must be active from Phase 2 when `A3` (Tool Calling) is introduced so *Default deny* is never violated.
4. **Dashboard Accessibility & Lazy World Loading (`Section 7.1`, `Section 7.5`, `Section 10.3`):** While Craftoria opens to World View by default, `PROPOSED`: support direct navigation to `/dashboard` (without initializing heavy PixiJS world bundles) so users on low-end devices or headless workflows can manage agents immediately.
5. **Single-User / Private Scope Alignment:** Craftoria has no multiplayer or PvP. `users` (`Section 5.2`) and `I8` (Authentication) exist to protect the owner's local or self-hosted VPS instance (`Section 12.1`) and trusted devices (`H10`), not for multi-tenant or social gameplay.
6. **Asset Pipeline & Performance (`Section 9.5–9.7`, `Section 10.3`):** All 12 asset categories must be tracked in the Asset Manifest (`Section 9.4`), license-checked for commercial/modification/redistribution rights, and loaded in biome/core bundles with viewport culling and bounded active entity counts.

---

## 10. Open Questions & Decisions Requiring Confirmation

Consolidated from [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md) (`Section 15`) and cross-feature analysis:

1. **Tile Size & Sprite Resolution (`W33`–`W35`):** Finalize `16×16` vs. `32×32` px tiles and animation frame standards via prototype (`Section 9.2`, `Section 15`).
2. **Visual Palette & Identity (`Section 9.1`, `Section 15`):** Lock final pixel-art color palette and Craftoria's distinct visual identity.
3. **World Scale, Generation & Persistence (`W6`, `W10`, `Section 15`):** Define final Overworld scale, procedural generation parameters, how authored sub-areas (`W2`–`W5`) integrate with procedural terrain, and exact SQLite persistence granularity (seed + deltas vs. chunk snapshots).
4. **Biome Level Balancing (`W1`, `W30`, `Section 8.1`):** Validate or adjust the proposed Lv 1–15 biome unlock thresholds.
5. **NPC Behavior Complexity (`W11`, `Section 15`):** Determine scope of NPC schedules, dialogue, and AI/scripted behaviors.
6. **Sandboxing / Process Isolation (`I5`, `Section 12.2`):** Specify the concrete OS/container isolation mechanism for running untrusted tools, terminal commands (`D3`), MCP servers (`D7`), and plugins (`L1`) inside the single-container Docker MVP.
7. **Authentication & Channel Bridge Mechanics (`I8`, `H7`, `H10`):** Finalize exact auth mechanism (session cookies/JWT/API tokens) for self-hosted cloud deployments and the exact transport/bridge mechanism for `H7` (WhatsApp Integration).
8. **Plugin Trust & Distribution Policy (`L1`, `Section 15`):** Define signing, review, and trust rules for third-party plugins.
9. **Provider/Model Configuration UX (`A6`, `L2`, `Section 15`):** Finalize beginner vs. advanced UX for configuring providers, routing rules, and fallbacks.
10. **Performance Budgets (`Section 10.3`, `Section 15`):** Establish concrete FPS, RAM, active entity, and WebSocket event-rate budgets after target-device prototyping.
11. **Update, Migration & Licensing Policies (`Section 15`):** Finalize Craftoria's own software license and backward-compatibility policy for DB migrations and backups (`M9`).
