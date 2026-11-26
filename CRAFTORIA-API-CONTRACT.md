# CRAFTORIA — API CONTRACT & COMMUNICATION PROTOCOL SPECIFICATION

## 1. Document Metadata

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria API Contract & Communication Protocol Specification |
| **Version / Status** | Draft v0.1 — API & Protocol Specification |
| **Date** | 26 November 2026 |
| **Transport & Runtime** | Rust Modular Monolith, Tokio, Axum HTTP/REST + WebSocket, In-Process Event Bus |
| **Source Documents** | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md), [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md), [CRAFTORIA-FEATURE-SPECIFICATIONS.md](./CRAFTORIA-FEATURE-SPECIFICATIONS.md), [CRAFTORIA-DATABASE-SCHEMA.md](./CRAFTORIA-DATABASE-SCHEMA.md) |

---

## 2. Executive Summary

This document defines the complete communication contracts for **Craftoria** across:
1. **Public & Client REST API** (`/api/v1/*`, `PROPOSED`, plus `/v1/*` OpenAI-compatible routes `L3` and `/webhooks/*` `F5`).
2. **Real-Time WebSocket API** (`/api/v1/ws`, `PROPOSED`) for streaming responses, task/subagent updates, approvals, notifications, and World synchronization.
3. **Internal In-Process Event Bus** (`tokio::sync::broadcast` / `mpsc` + SQLite `system_events` transactional outbox, `PROPOSED`) connecting domains inside the Rust modular monolith without external brokers.
4. **Agent-to-World Integration Contract** enforcing one-way projection from authoritative backend execution to visual world state.
5. **External Integration Boundaries** for AI Providers (`L2`), MCP Servers (`D7`), Messaging Channels (`H5`–`H7`), and Webhooks (`F5`).

---

## 3. Product & Architecture Context

- **Core Identity:** Craftoria is an **AI Agent Platform** presented through a cozy 2D pixel-art world. The backend Agent Runtime is authoritative; World Simulation is a visual presentation and optional gameplay layer.
- **Four Domains:** `Agent`, `World`, `Progression`, and `Presentation` (Svelte 5 + TypeScript + PixiJS).
- **Non-Negotiable Constraints:**
  - World animations never determine task success; closing World View never stops agent execution.
  - Player XP/Level (`W29`, `W30`) never gate core agent features; Character HP/Mana (`W31`, `W32`) are strictly separate from AI tokens and Compute Budget (`W42`).
  - Control Dashboard (`H1`) is fully operable independently of World View.
  - Single-user/private product (no multiplayer/PvP), supporting Local and Docker Compose Self-Hosted Cloud deployments.
  - Rust modular monolith (`Axum`, `Tokio`, `SQLx`/`SQLite`) — no microservices or external message brokers (`Kafka`, `RabbitMQ`, `Redis`) for MVP.

---

## 4. API Architecture Overview

### 4.1 Participant Communication Matrix

| Participant | Primary Mechanism(s) | Boundary Classification |
|---|---|---|
| **Web Frontend / Control Dashboard / World View** | REST (`/api/v1/*`) + WebSocket (`/api/v1/ws`) | Public Client API |
| **External API Clients / IDEs** | REST (`/api/v1/*`, `/v1/chat/completions`, `/v1/models`) | Public API (`I8`/`I9` gated) |
| **External Channels (Telegram, Discord, WhatsApp)** | Inbound Channel Adapters -> Gateway Services (`H9`) | External Integration |
| **External Webhook Senders** | HTTP POST `/webhooks/{route_token}` | External Integration |
| **Agent Runtime / Orchestrator / Subagents** | Internal Rust Service Traits + Event Bus + SQLite Write Coordinator | Internal Application |
| **Tool Registry / Workspace / Memory / Scheduler** | Internal Rust Service Calls + Event Bus + SQLite | Internal Application |
| **Provider Router / Adapters & MCP Client** | Outbound `Reqwest` HTTP / Stdio / SSE -> Internal Normalized Trait | External Integration |
| **World Simulation & Progression** | Subscribes to Internal Event Bus -> updates `world_*` / `quests` / `player_*` -> emits `world.*` WS events | Internal Application |

### 4.2 Communication Architecture Diagram

```mermaid
flowchart LR
    subgraph Clients["Presentation & External Clients"]
        UI["Svelte 5 Control Dashboard"]
        WV["PixiJS World View"]
        EXT["External API / CLI / Webhooks / Channels"]
    end

    subgraph Gateway["Axum API Gateway (H3/H4)"]
        REST["REST Router (/api/v1, /v1)"]
        WS["WebSocket Hub (/api/v1/ws)"]
        AUTH["AuthN / AuthZ / Rate Limit (I8/I9)"]
    end

    subgraph Core["Rust Modular Monolith (Tokio)"]
        APP["Application Services"]
        AG["Agent Runtime & Orchestrator (A1, E1)"]
        TR["Tool Registry & Workspace (D1, G1)"]
        MEM["Memory & Scheduler (B1, F1)"]
        BUS["In-Process Event Bus + Outbox"]
        WLD["World & Progression Engine (W1-W42)"]
    end

    subgraph Infra["Persistence & External Services"]
        DB["SQLite WAL + Write Coordinator"]
        FS["Workspaces / Artifacts / Checkpoints"]
        AI["AI Providers (OpenAI/Anthropic/Ollama)"]
        MCP["MCP Servers (Stdio/HTTP)"]
    end

    UI <-->|HTTP / WS| AUTH
    WV <-->|HTTP / WS| AUTH
    EXT -->|HTTP| AUTH
    AUTH --> REST
    AUTH --> WS
    REST --> APP
    APP --> AG
    APP --> TR
    APP --> MEM
    APP --> WLD
    AG -->|Commands| TR
    AG -->|Commands| MEM
    AG -->|Publish| BUS
    TR -->|Publish| BUS
    MEM -->|Publish| BUS
    BUS -->|Subscribe| WLD
    BUS -->|Push| WS
    AG --> DB
    WLD --> DB
    TR --> FS
    AG <-->|Reqwest| AI
    TR <-->|MCP| MCP
```

### 4.3 Boundary Separation

- **Public API:** Versioned REST (`/api/v1/*`, `/v1/*`) and WebSocket (`/api/v1/ws`) terminated at Axum with `I8`/`I9` enforcement.
- **Internal Application Interfaces:** Rust trait/service calls and typed Event Bus messages inside the monolith. Never exposed directly over HTTP.
- **External Integration Interfaces:** Outbound AI providers (`L2`), MCP (`D7`), messaging channels (`H5`–`H7`), and inbound webhooks (`F5`)—all subject to `I4` secret isolation and `I10` untrusted-input boundaries.

---

## 5. API Design Principles

- **Predictable REST:** Plural noun resources (`/agents`, `/tasks`, `/sessions`), standard HTTP verbs (`GET`, `POST`, `PATCH`, `DELETE`), and explicit action sub-resources (`/tasks/{id}/cancel`).
- **JSON & UTC:** `application/json` for ordinary payloads (binary/streaming download for `artifacts/{id}/download`); ISO-8601 UTC timestamps (`YYYY-MM-DDTHH:MM:SS.sssZ`).
- **Stable Identifiers:** UUID strings (`id`) in API contracts; never expose SQLite internal `rowid`.
- **Async Honesty:** Asynchronous agent/workflow/backup starts return `202 Accepted` with resource/job IDs, never `200 OK` pretending completion.
- **Security by Default:** Default deny, `I8`/`I9` checks on every protected route, `I4` secret redaction on all responses/errors.

---

## 6. REST API Conventions

- **Base Path (`PROPOSED`):** `/api/v1` for native Craftoria endpoints; `/v1` for OpenAI-compatible endpoints (`L3`); `/webhooks` for external webhook ingress (`F5`); `/health` for unauthenticated minimal liveness (`K8`).
- **Compatibility Policy:** Additive fields are non-breaking; breaking contract changes increment `/api/v2` with documented deprecation window (`PROPOSED`).

---

## 7. REST Endpoint Inventory

| Group | Endpoints |
|---|---|
| **A. System & Health** | `GET /health`, `GET /api/v1/system/status`, `GET /api/v1/system/config` |
| **B. Agents** | `GET /api/v1/agents`, `POST /api/v1/agents`, `GET /api/v1/agents/{id}`, `PATCH /api/v1/agents/{id}`, `DELETE /api/v1/agents/{id}` |
| **C. Sessions & Conversations** | `GET /api/v1/sessions`, `POST /api/v1/sessions`, `GET /api/v1/sessions/{id}`, `PATCH /api/v1/sessions/{id}`, `GET /api/v1/sessions/{id}/messages`, `POST /api/v1/sessions/{id}/messages`, `POST /api/v1/sessions/{id}/steer` |
| **D. Tasks & Executions** | `GET /api/v1/tasks`, `POST /api/v1/tasks`, `GET /api/v1/tasks/{id}`, `POST /api/v1/tasks/{id}/cancel`, `POST /api/v1/tasks/{id}/pause`, `POST /api/v1/tasks/{id}/resume`, `POST /api/v1/tasks/{id}/retry`, `GET /api/v1/tasks/{id}/events` |
| **E. Multi-Agent** | `GET /api/v1/tasks/{id}/subagents`, `POST /api/v1/tasks/{id}/delegate` |
| **F. Providers & Models** | `GET /api/v1/providers`, `POST /api/v1/providers`, `PATCH /api/v1/providers/{id}`, `POST /api/v1/providers/{id}/test`, `GET /api/v1/models` |
| **G. Memory** | `GET /api/v1/memories`, `POST /api/v1/memories`, `PATCH /api/v1/memories/{id}`, `DELETE /api/v1/memories/{id}` |
| **H. Skills** | `GET /api/v1/skills`, `POST /api/v1/skills`, `PATCH /api/v1/skills/{id}`, `POST /api/v1/skills/{id}/validate`, `DELETE /api/v1/skills/{id}` |
| **I. Tools & MCP** | `GET /api/v1/tools`, `POST /api/v1/tools`, `PATCH /api/v1/tools/{id}`, `GET /api/v1/mcp-servers`, `POST /api/v1/mcp-servers`, `PATCH /api/v1/mcp-servers/{id}` |
| **J. Automation & Scheduling** | `GET /api/v1/jobs`, `POST /api/v1/jobs`, `PATCH /api/v1/jobs/{id}`, `POST /api/v1/jobs/{id}/trigger`, `DELETE /api/v1/jobs/{id}`, `GET /api/v1/hooks`, `POST /api/v1/hooks` |
| **K. Workflows & Batches** | `GET /api/v1/workflows`, `POST /api/v1/workflows`, `POST /api/v1/workflows/{id}/execute`, `GET /api/v1/batches`, `POST /api/v1/batches` |
| **L. Workspace & Files** | `GET /api/v1/workspaces`, `POST /api/v1/workspaces`, `GET /api/v1/workspaces/{id}/files`, `GET /api/v1/workspaces/{id}/files/content`, `PUT /api/v1/workspaces/{id}/files/content`, `GET /api/v1/workspaces/{id}/checkpoints`, `POST /api/v1/checkpoints/{id}/rollback` |
| **M. Artifacts** | `GET /api/v1/artifacts`, `GET /api/v1/artifacts/{id}`, `GET /api/v1/artifacts/{id}/download`, `DELETE /api/v1/artifacts/{id}` |
| **N. Approvals & Permissions** | `GET /api/v1/approvals`, `POST /api/v1/approvals/{id}/decide`, `GET /api/v1/permission-profiles`, `POST /api/v1/permission-profiles`, `GET /api/v1/audit-logs` |
| **O. Observability** | `GET /api/v1/tool-executions`, `GET /api/v1/usage`, `GET /api/v1/metrics` |
| **P. Integrations & Notifications** | `GET /api/v1/channels`, `POST /api/v1/channels`, `GET /api/v1/webhooks`, `POST /api/v1/webhooks`, `GET /api/v1/notifications`, `POST /api/v1/notifications/{id}/read` |
| **Q. World** | `GET /api/v1/world`, `GET /api/v1/world/chunks`, `POST /api/v1/world/actions`, `GET /api/v1/world/inventory`, `POST /api/v1/world/craft`, `GET /api/v1/world/pins`, `POST /api/v1/world/pins`, `DELETE /api/v1/world/pins/{id}` |
| **R. Progression** | `GET /api/v1/progression`, `GET /api/v1/quests`, `POST /api/v1/quests/{id}/claim` |
| **S. Agent-World Integration** | `GET /api/v1/world/bindings`, `GET /api/v1/compute-budgets` |
| **T. Backup & Restore** | `GET /api/v1/backups`, `POST /api/v1/backups`, `POST /api/v1/backups/{id}/restore` |
| **U. Auth, OpenAI & Ingress** | `POST /api/v1/auth/login`, `POST /api/v1/auth/logout`, `GET /api/v1/devices`, `POST /api/v1/devices/{id}/revoke`, `POST /v1/chat/completions`, `GET /v1/models`, `POST /webhooks/{route_token}` |

---

## 8. Detailed REST Endpoint Specifications

### A. System & Health

#### GET /health
**Purpose:** Lightweight liveness probe confirming the Rust backend and SQLite database are responsive (`K8`).  
**Authentication:** None (public liveness).  
**Authorization:** None.  
**Request Parameters:** None.  
**Request Example:** `GET /health`  
**Request Validation:** None.  
**Success Response:** `{"status":"ok","database":"connected"}`  
**HTTP Status Codes:** `200 OK`, `503 Service Unavailable`  
**Error Responses:** `503` if SQLite `SELECT 1` fails.  
**Side Effects:** None.  
**Idempotency:** Yes (read-only).  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/system/status
**Purpose:** Detailed subsystem health (database, AI providers, MCP servers, channels) and runtime metrics (`K4`, `K8`).  
**Authentication:** Required (`I8`).  
**Authorization:** `system:read` (`I9`).  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/system/status`  
**Request Validation:** None.  
**Success Response:** `{"data":{"version":"0.1.0","uptime_sec":3600,"database":"healthy","active_tasks":2,"providers":[{"id":"p1","health":"healthy"}]},"meta":{"request_id":"req_1"}}`  
**HTTP Status Codes:** `200 OK`, `401 Unauthorized`, `403 Forbidden`  
**Error Responses:** `401`/`403` on invalid auth.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/system/config
**Purpose:** Retrieve non-secret runtime configuration and `app_settings` (`L5`).  
**Authentication:** Required (`I8`).  
**Authorization:** `config:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/system/config`  
**Request Validation:** None.  
**Success Response:** `{"data":{"deployment_mode":"local","default_risk_policy":"ask_medium","animations_enabled":true},"meta":{"request_id":"req_2"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope (`Section 10`).  
**Side Effects:** None (secrets strictly excluded per `I4`).  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

---

### B. Agents

#### GET /api/v1/agents
**Purpose:** List configured agents (`E5`) with optional status/enabled filters.  
**Authentication:** Required.  
**Authorization:** `agents:read`.  
**Request Parameters:** Query: `enabled` (bool), `status` (enum), `cursor`, `limit`.  
**Request Example:** `GET /api/v1/agents?enabled=true&limit=20`  
**Request Validation:** `limit` bounded (`PROPOSED`: 1–100).  
**Success Response:** `{"data":[{"id":"ag_1","name":"Main Agent","role_id":"role_main","status":"idle","enabled":true}],"meta":{"request_id":"req_3","next_cursor":null}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`  
**Error Responses:** `400` on invalid filter/cursor.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/agents
**Purpose:** Create a new agent in `agents` (`E5`).  
**Authentication:** Required.  
**Authorization:** `agents:write`.  
**Request Parameters:** JSON body (`name`, `role_id`, `permission_profile_id`, `workspace_id`, `preferred_model_id`).  
**Request Example:** `{"name":"Researcher","role_id":"role_res","permission_profile_id":"prof_ro"}`  
**Request Validation:** Unique `name`, valid `role_id` & `permission_profile_id` FKs.  
**Success Response:** `{"data":{"id":"ag_2","name":"Researcher","status":"idle","enabled":true},"meta":{"request_id":"req_4"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `409 Conflict`, `422`  
**Error Responses:** `409` if agent name exists; `422` if FK invalid.  
**Side Effects:** Inserts `agents` row; emits `agent.created`.  
**Idempotency:** Safe with `Idempotency-Key` (`PROPOSED`).  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/agents/{id}
**Purpose:** Retrieve full agent configuration, capabilities, and live status (`E5`).  
**Authentication:** Required.  
**Authorization:** `agents:read`.  
**Request Parameters:** Path: `id` (UUID).  
**Request Example:** `GET /api/v1/agents/ag_1`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":{"id":"ag_1","name":"Main Agent","role_id":"role_main","permission_profile_id":"prof_std","status":"running"},"meta":{"request_id":"req_5"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404 Not Found`  
**Error Responses:** `404 AGENT_NOT_FOUND`.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### PATCH /api/v1/agents/{id}
**Purpose:** Update agent configuration, model preference, workspace, or `enabled` flag (`E5`).  
**Authentication:** Required.  
**Authorization:** `agents:write`.  
**Request Parameters:** Path: `id`; Body: partial agent fields.  
**Request Example:** `{"enabled":false,"preferred_model_id":"mod_claude"}`  
**Request Validation:** Valid FKs; non-empty update.  
**Success Response:** `{"data":{"id":"ag_1","enabled":false},"meta":{"request_id":"req_6"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `404`, `409`  
**Error Responses:** `404 AGENT_NOT_FOUND`, `409` on duplicate name.  
**Side Effects:** Updates `agents`; emits `agent.updated`; records `audit_logs` if permission profile changed.  
**Idempotency:** Yes (for identical state).  
**Rate Limiting:** `OPEN DECISION`.

#### DELETE /api/v1/agents/{id}
**Purpose:** Delete an agent when no active tasks are running (`E5`).  
**Authentication:** Required.  
**Authorization:** `agents:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `DELETE /api/v1/agents/ag_2`  
**Request Validation:** Check no `RUNNING` tasks reference `id`.  
**Success Response:** `204 No Content`  
**HTTP Status Codes:** `204 No Content`, `401`, `403`, `404`, `409 Conflict`  
**Error Responses:** `409 AGENT_HAS_ACTIVE_TASKS`.  
**Side Effects:** Deletes `agents` row.  
**Idempotency:** Second delete returns `404`.  
**Rate Limiting:** `OPEN DECISION`.

---

### C. Agent Sessions & Conversations

#### GET /api/v1/sessions
**Purpose:** List conversation sessions (`A9`) with workspace/status filtering.  
**Authentication:** Required.  
**Authorization:** `sessions:read`.  
**Request Parameters:** Query: `workspace_id`, `status`, `cursor`, `limit`.  
**Request Example:** `GET /api/v1/sessions?status=active`  
**Request Validation:** Valid status enum.  
**Success Response:** `{"data":[{"id":"sess_1","title":"Refactor API","agent_id":"ag_1","status":"active"}],"meta":{"request_id":"req_7"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/sessions
**Purpose:** Create a new isolated session (`A9`).  
**Authentication:** Required.  
**Authorization:** `sessions:write`.  
**Request Parameters:** Body: `agent_id`, optional `workspace_id`, `title`.  
**Request Example:** `{"agent_id":"ag_1","workspace_id":"ws_1","title":"Auth Design"}`  
**Request Validation:** Valid `agent_id` and `workspace_id`.  
**Success Response:** `{"data":{"id":"sess_2","agent_id":"ag_1","workspace_id":"ws_1","status":"active"},"meta":{"request_id":"req_8"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `422`  
**Error Responses:** `422` if agent/workspace missing.  
**Side Effects:** Inserts `sessions` row; emits `session.created`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/sessions/{id}
**Purpose:** Retrieve session metadata and compaction summary (`A5`, `A9`).  
**Authentication:** Required.  
**Authorization:** `sessions:read`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `GET /api/v1/sessions/sess_1`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":{"id":"sess_1","title":"Refactor API","status":"active","compaction_summary":null},"meta":{"request_id":"req_9"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `404 SESSION_NOT_FOUND`.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### PATCH /api/v1/sessions/{id}
**Purpose:** Update session title, workspace binding, or archive status (`A9`).  
**Authentication:** Required.  
**Authorization:** `sessions:write`.  
**Request Parameters:** Path: `id`; Body: `title`, `status`.  
**Request Example:** `{"status":"archived"}`  
**Request Validation:** Valid status (`active`/`paused`/`archived`).  
**Success Response:** `{"data":{"id":"sess_1","status":"archived"},"meta":{"request_id":"req_10"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `404`  
**Error Responses:** `404 SESSION_NOT_FOUND`.  
**Side Effects:** Updates `sessions`.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/sessions/{id}/messages
**Purpose:** Retrieve paginated conversation history (`A10`) even when offline from AI providers.  
**Authentication:** Required.  
**Authorization:** `sessions:read`.  
**Request Parameters:** Path: `id`; Query: `cursor` (`seq_no`), `limit`.  
**Request Example:** `GET /api/v1/sessions/sess_1/messages?limit=50`  
**Request Validation:** Bounded `limit`.  
**Success Response:** `{"data":[{"id":"msg_1","seq_no":1,"role":"user","content":"Check tests","created_at":"2026-11-26T10:00:00Z"}],"meta":{"request_id":"req_11","next_cursor":"1"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `404 SESSION_NOT_FOUND`.  
**Side Effects:** None (secrets redacted `I4`).  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/sessions/{id}/messages
**Purpose:** Submit a user message/prompt (`H2`) which persists the message and asynchronously starts an agent task; streaming tokens arrive over WebSocket (`H4`, `A8`).  
**Authentication:** Required.  
**Authorization:** `tasks:write`.  
**Request Parameters:** Path: `id`; Body: `content`, optional `attachments` (`G6`, `J1`, `J4`), `Idempotency-Key` header.  
**Request Example:** `{"content":"Summarize src/main.rs","attachments":[{"type":"file_ref","path":"src/main.rs"}]}`  
**Request Validation:** Non-empty `content` or attachments; `I6` path check on file refs.  
**Success Response:** `{"data":{"message_id":"msg_2","task_id":"tsk_1","status":"CREATED"},"meta":{"request_id":"req_12"}}`  
**HTTP Status Codes:** `202 Accepted`, `400`, `401`, `403`, `404`, `422`  
**Error Responses:** `403 WORKSPACE_BOUNDARY_VIOLATION` if file ref escapes workspace.  
**Side Effects:** Persists `messages` + `tasks`, starts Tokio worker, emits `task.created`.  
**Idempotency:** Safe with `Idempotency-Key` header.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/sessions/{id}/steer
**Purpose:** Send live steering instruction, clarification reply (`M3`), or cancel signal (`M4`) to an active session.  
**Authentication:** Required.  
**Authorization:** `tasks:write`.  
**Request Parameters:** Path: `id`; Body: `action` (`redirect`/`clarify`/`cancel`), optional `content`.  
**Request Example:** `{"action":"clarify","content":"Use SQLite FTS5"}`  
**Request Validation:** Active task in session required for `clarify`.  
**Success Response:** `{"data":{"session_id":"sess_1","task_id":"tsk_1","status":"RUNNING"},"meta":{"request_id":"req_13"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `404`, `409 Conflict`  
**Error Responses:** `409 NO_ACTIVE_TASK`.  
**Side Effects:** Resumes/steers/cancels active Tokio task; persists `task_events`.  
**Idempotency:** `cancel` is idempotent; `redirect`/`clarify` deduplicated by `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

---

### D. Tasks & Executions

#### GET /api/v1/tasks
**Purpose:** List tasks (`K7`) filtered by status, agent, workspace, or session.  
**Authentication:** Required.  
**Authorization:** `tasks:read`.  
**Request Parameters:** Query: `status`, `agent_id`, `workspace_id`, `cursor`, `limit`.  
**Request Example:** `GET /api/v1/tasks?status=RUNNING`  
**Request Validation:** Valid status enum.  
**Success Response:** `{"data":[{"id":"tsk_1","status":"RUNNING","agent_id":"ag_1","created_at":"2026-11-26T10:00:00Z"}],"meta":{"request_id":"req_14"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/tasks
**Purpose:** Enqueue a standalone background task (`A1`, `F3`).  
**Authentication:** Required.  
**Authorization:** `tasks:write`.  
**Request Parameters:** Body: `agent_id`, `prompt`, optional `workspace_id`, `goal_id`.  
**Request Example:** `{"agent_id":"ag_1","workspace_id":"ws_1","prompt":"Run cargo test"}`  
**Request Validation:** Valid `agent_id`; non-empty prompt.  
**Success Response:** `{"data":{"id":"tsk_2","status":"CREATED","correlation_id":"cor_2"},"meta":{"request_id":"req_15"}}`  
**HTTP Status Codes:** `202 Accepted`, `400`, `401`, `403`, `422`  
**Error Responses:** `422` on missing/disabled agent.  
**Side Effects:** Persists `tasks` + `task_events`; launches Tokio worker; emits `task.created`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/tasks/{id}
**Purpose:** Inspect authoritative task status, plan, iteration count, result, or error (`K7`).  
**Authentication:** Required.  
**Authorization:** `tasks:read`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `GET /api/v1/tasks/tsk_1`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":{"id":"tsk_1","status":"COMPLETED","iteration_count":3,"result_summary":"Done"},"meta":{"request_id":"req_16"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `404 TASK_NOT_FOUND`.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/tasks/{id}/cancel
**Purpose:** Cancel an active task, cascading to child subagents (`E9`) and processes (`D4`, `M4`).  
**Authentication:** Required.  
**Authorization:** `tasks:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `POST /api/v1/tasks/tsk_1/cancel`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":{"id":"tsk_1","status":"CANCELLED"},"meta":{"request_id":"req_17"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`, `409 Conflict`  
**Error Responses:** `409` if already `COMPLETED`/`FAILED` (`PROPOSED`: or idempotent `200`).  
**Side Effects:** Aborts Tokio task, kills child processes, cancels `subagent_runs`, emits `task.cancelled`.  
**Idempotency:** Yes for repeated cancel on `CANCELLED` task.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/tasks/{id}/pause
**Purpose:** Pause a `RUNNING` task (`F9`).  
**Authentication:** Required.  
**Authorization:** `tasks:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `POST /api/v1/tasks/tsk_1/pause`  
**Request Validation:** Task must be `RUNNING`.  
**Success Response:** `{"data":{"id":"tsk_1","status":"PAUSED"},"meta":{"request_id":"req_18"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`, `409 Conflict`  
**Error Responses:** `409 INVALID_STATE_TRANSITION`.  
**Side Effects:** Transitions state to `PAUSED` in SQLite; emits `task.paused`.  
**Idempotency:** Yes if already `PAUSED`.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/tasks/{id}/resume
**Purpose:** Resume a `PAUSED` task from its saved checkpoint (`F9`, `K6`).  
**Authentication:** Required.  
**Authorization:** `tasks:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `POST /api/v1/tasks/tsk_1/resume`  
**Request Validation:** Task must be `PAUSED`.  
**Success Response:** `{"data":{"id":"tsk_1","status":"RUNNING"},"meta":{"request_id":"req_19"}}`  
**HTTP Status Codes:** `202 Accepted`, `401`, `403`, `404`, `409`  
**Error Responses:** `409 INVALID_STATE_TRANSITION`.  
**Side Effects:** Re-schedules Tokio worker; emits `task.resumed`.  
**Idempotency:** Yes if already `RUNNING`.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/tasks/{id}/retry
**Purpose:** Retry a `FAILED` task (`F8`, `K6`).  
**Authentication:** Required.  
**Authorization:** `tasks:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `POST /api/v1/tasks/tsk_1/retry`  
**Request Validation:** Task must be `FAILED`.  
**Success Response:** `{"data":{"id":"tsk_1","status":"RUNNING"},"meta":{"request_id":"req_20"}}`  
**HTTP Status Codes:** `202 Accepted`, `401`, `403`, `404`, `409`  
**Error Responses:** `409 INVALID_STATE_TRANSITION`.  
**Side Effects:** Resets error/transitions to `RUNNING`; emits `task.started`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/tasks/{id}/events
**Purpose:** Retrieve chronological `task_events` timeline (`K7`, `K9`).  
**Authentication:** Required.  
**Authorization:** `tasks:read`.  
**Request Parameters:** Path: `id`; Query: `after_seq`, `limit`.  
**Request Example:** `GET /api/v1/tasks/tsk_1/events?after_seq=0`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":[{"id":"te_1","seq_no":0,"event_type":"task.created","to_status":"CREATED"}],"meta":{"request_id":"req_21"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `404 TASK_NOT_FOUND`.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

---

### E. Multi-Agent

#### GET /api/v1/tasks/{id}/subagents
**Purpose:** List child `subagent_runs` and parent-child lineage for a task (`E9`).  
**Authentication:** Required.  
**Authorization:** `tasks:read`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `GET /api/v1/tasks/tsk_1/subagents`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":[{"id":"sub_1","child_task_id":"tsk_2","role_id":"role_res","depth":1,"status":"COMPLETED"}],"meta":{"request_id":"req_22"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `404 TASK_NOT_FOUND`.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/tasks/{id}/delegate
**Purpose:** Explicitly delegate a sub-task to a subagent role (`E1`).  
**Authentication:** Required.  
**Authorization:** `tasks:write`.  
**Request Parameters:** Path: `id`; Body: `role_id`, `brief`, optional `permission_profile_id`.  
**Request Example:** `{"role_id":"role_res","brief":"Inspect Cargo.toml dependencies"}`  
**Request Validation:** Depth limit check (`E9`); permission non-escalation check (`E1`).  
**Success Response:** `{"data":{"subagent_run_id":"sub_2","child_task_id":"tsk_3","status":"RUNNING"},"meta":{"request_id":"req_23"}}`  
**HTTP Status Codes:** `202 Accepted`, `400`, `401`, `403`, `404`, `422`  
**Error Responses:** `403 PERMISSION_ESCALATION_DENIED`.  
**Side Effects:** Inserts child `tasks` + `subagent_runs`; emits `subagent.spawned`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

---

### F. Providers & Models

#### GET /api/v1/providers
**Purpose:** List configured AI providers without exposing credentials (`A6`, `L2`, `I4`).  
**Authentication:** Required.  
**Authorization:** `providers:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/providers`  
**Request Validation:** None.  
**Success Response:** `{"data":[{"id":"p1","name":"OpenAI","provider_type":"openai","health_status":"healthy","enabled":true}],"meta":{"request_id":"req_24"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None (credentials omitted; only `secret_ref_id`/masked preview).  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/providers
**Purpose:** Register an AI provider or custom endpoint (`L2`), storing any API key via `I4` Secret Manager.  
**Authentication:** Required.  
**Authorization:** `providers:write`.  
**Request Parameters:** Body: `name`, `provider_type`, `base_url`, optional `api_key` (routed to `I4`), `config_json`.  
**Request Example:** `{"name":"Local Ollama","provider_type":"ollama","base_url":"http://127.0.0.1:11434"}`  
**Request Validation:** Valid URL and provider type.  
**Success Response:** `{"data":{"id":"p2","name":"Local Ollama","enabled":true},"meta":{"request_id":"req_25"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `409`, `422`  
**Error Responses:** `409` on duplicate name.  
**Side Effects:** Stores secret in `I4` + `secret_references`, inserts `providers`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### PATCH /api/v1/providers/{id}
**Purpose:** Update provider configuration, fallback/routing metadata, or rotate secret (`A6`, `A7`, `L2`).  
**Authentication:** Required.  
**Authorization:** `providers:write`.  
**Request Parameters:** Path: `id`; Body: partial provider fields.  
**Request Example:** `{"enabled":true}`  
**Request Validation:** Valid fields.  
**Success Response:** `{"data":{"id":"p2","enabled":true},"meta":{"request_id":"req_26"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `404`  
**Error Responses:** `404 PROVIDER_NOT_FOUND`.  
**Side Effects:** Updates `providers` (and `I4` if key rotated).  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/providers/{id}/test
**Purpose:** Test live connectivity to a configured provider (`K8`, `L2`).  
**Authentication:** Required.  
**Authorization:** `providers:read`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `POST /api/v1/providers/p2/test`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":{"provider_id":"p2","health_status":"healthy","latency_ms":42},"meta":{"request_id":"req_27"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`, `502 Bad Gateway`, `504 Gateway Timeout`  
**Error Responses:** `502`/`504` if provider unreachable (updates `health_status`).  
**Side Effects:** Updates `providers.health_status`.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/models
**Purpose:** List available models with capabilities and micro-USD pricing (`A6`, `K5`).  
**Authentication:** Required.  
**Authorization:** `providers:read`.  
**Request Parameters:** Query: `provider_id`, `supports_vision`, `supports_tools`.  
**Request Example:** `GET /api/v1/models?supports_vision=true`  
**Request Validation:** Valid boolean filters.  
**Success Response:** `{"data":[{"id":"m1","model_name":"gpt-4o","context_window":128000,"supports_vision":true,"supports_tools":true}],"meta":{"request_id":"req_28"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

---

### G. Memory

#### GET /api/v1/memories
**Purpose:** Search and list scoped memories (`B5`, `B6`) using `memories_fts`.  
**Authentication:** Required.  
**Authorization:** `memories:read`.  
**Request Parameters:** Query: `scope_type` (`user`/`project`/`agent`/`session`), `scope_id`, `q`, `cursor`, `limit`.  
**Request Example:** `GET /api/v1/memories?scope_type=project&scope_id=ws_1&q=sqlite`  
**Request Validation:** Mandatory `scope_type` & `scope_id` for isolation (`B6`).  
**Success Response:** `{"data":[{"id":"mem_1","scope_type":"project","scope_id":"ws_1","content":"Use SQLite WAL mode"}],"meta":{"request_id":"req_29"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`  
**Error Responses:** `400` if scope missing.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/memories
**Purpose:** Create a curated persistent memory (`B1`–`B3`).  
**Authentication:** Required.  
**Authorization:** `memories:write`.  
**Request Parameters:** Body: `scope_type`, `scope_id`, `content`, optional `tags`.  
**Request Example:** `{"scope_type":"user","scope_id":"default","content":"Prefer concise Rust examples"}`  
**Request Validation:** Valid scope; secret scan (`I4`).  
**Success Response:** `{"data":{"id":"mem_2","scope_type":"user"},"meta":{"request_id":"req_30"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `422`  
**Error Responses:** `422` if content empty.  
**Side Effects:** Inserts `memories` + updates `memories_fts`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### PATCH /api/v1/memories/{id}
**Purpose:** Update/curate an existing memory entry (`B6`).  
**Authentication:** Required.  
**Authorization:** `memories:write`.  
**Request Parameters:** Path: `id`; Body: `content`, `tags`.  
**Request Example:** `{"content":"Prefer concise Rust 2021 examples"}`  
**Request Validation:** Secret redaction (`I4`).  
**Success Response:** `{"data":{"id":"mem_2","updated_at":"2026-11-26T10:05:00Z"},"meta":{"request_id":"req_31"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `404`  
**Error Responses:** `404 MEMORY_NOT_FOUND`.  
**Side Effects:** Updates `memories` & `memories_fts`.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### DELETE /api/v1/memories/{id}
**Purpose:** Delete a memory entry (`B6`).  
**Authentication:** Required.  
**Authorization:** `memories:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `DELETE /api/v1/memories/mem_2`  
**Request Validation:** Valid UUID.  
**Success Response:** `204 No Content`  
**HTTP Status Codes:** `204 No Content`, `401`, `403`, `404`  
**Error Responses:** `404 MEMORY_NOT_FOUND`.  
**Side Effects:** Deletes from `memories` & `memories_fts`.  
**Idempotency:** Second delete returns `404`.  
**Rate Limiting:** `OPEN DECISION`.

---

### H. Skills

#### GET /api/v1/skills
**Purpose:** List installed, custom, and proposed skills (`C4`, `C5`, `M1`).  
**Authentication:** Required.  
**Authorization:** `skills:read`.  
**Request Parameters:** Query: `enabled`, `validation_status`, `source_type`.  
**Request Example:** `GET /api/v1/skills?enabled=true`  
**Request Validation:** Valid enums.  
**Success Response:** `{"data":[{"id":"sk_1","name":"rust-review","version":"1.0.0","validation_status":"valid","enabled":true}],"meta":{"request_id":"req_32"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/skills
**Purpose:** Install or create a custom `SKILL.md` skill (`C1`, `C5`), automatically running `C6` validation and keeping it disabled/untrusted until approved.  
**Authentication:** Required.  
**Authorization:** `skills:write`.  
**Request Parameters:** Body: `name`, `source_type` (`custom`/`imported`), `content_markdown`.  
**Request Example:** `{"name":"db-check","source_type":"custom","content_markdown":"---\nname: db-check\n---"}`  
**Request Validation:** `SKILL.md` frontmatter parse (`C1`) + `C6` validation.  
**Success Response:** `{"data":{"id":"sk_2","validation_status":"valid","enabled":false},"meta":{"request_id":"req_33"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `409`, `422`  
**Error Responses:** `422 SKILL_VALIDATION_FAILED`.  
**Side Effects:** Writes skill file, inserts `skills` (`enabled=0`), runs `C6`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### PATCH /api/v1/skills/{id}
**Purpose:** Enable, disable, or update a validated skill (`C5`).  
**Authentication:** Required.  
**Authorization:** `skills:write`.  
**Request Parameters:** Path: `id`; Body: `enabled`, `content_markdown`.  
**Request Example:** `{"enabled":true}`  
**Request Validation:** Cannot enable if `validation_status != 'valid'` (`C6`) or unapproved (`M1`).  
**Success Response:** `{"data":{"id":"sk_2","enabled":true},"meta":{"request_id":"req_34"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `404`, `422`  
**Error Responses:** `422 SKILL_NOT_VALIDATED`.  
**Side Effects:** Updates `skills`; logs `audit_logs` if permissions elevated.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/skills/{id}/validate
**Purpose:** Re-run `C6` structural, dependency, and permission validation on a skill.  
**Authentication:** Required.  
**Authorization:** `skills:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `POST /api/v1/skills/sk_2/validate`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":{"id":"sk_2","validation_status":"valid","errors":[]},"meta":{"request_id":"req_35"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `404 SKILL_NOT_FOUND`.  
**Side Effects:** Updates `skills.validation_status`.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### DELETE /api/v1/skills/{id}
**Purpose:** Remove a non-builtin skill (`C5`).  
**Authentication:** Required.  
**Authorization:** `skills:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `DELETE /api/v1/skills/sk_2`  
**Request Validation:** Reject deleting `builtin` skills (`409`).  
**Success Response:** `204 No Content`  
**HTTP Status Codes:** `204 No Content`, `401`, `403`, `404`, `409`  
**Error Responses:** `409 CANNOT_DELETE_BUILTIN`.  
**Side Effects:** Removes `skills` row and user skill file.  
**Idempotency:** Second delete returns `404`.  
**Rate Limiting:** `OPEN DECISION`.

---

### I. Tools & MCP

#### GET /api/v1/tools
**Purpose:** List registered tools and their JSON schemas (`D1`, `D10`, `M7`).  
**Authentication:** Required.  
**Authorization:** `tools:read`.  
**Request Parameters:** Query: `source_type`, `enabled`.  
**Request Example:** `GET /api/v1/tools?enabled=true`  
**Request Validation:** Valid enums.  
**Success Response:** `{"data":[{"id":"tl_1","name":"read_file","source_type":"builtin","risk_tier":"low","schema":{}}],"meta":{"request_id":"req_36"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/tools
**Purpose:** Register a custom tool (`D8`) with JSON schema and risk tier.  
**Authentication:** Required.  
**Authorization:** `tools:write`.  
**Request Parameters:** Body: `name`, `description`, `schema_json`, `risk_tier`, `config_json`.  
**Request Example:** `{"name":"custom:lint","description":"Run custom lint","schema_json":{"type":"object"},"risk_tier":"medium","config_json":{}}`  
**Request Validation:** Valid JSON Schema (`M7`); non-shadowing name (`D1`).  
**Success Response:** `{"data":{"id":"tl_2","name":"custom:lint","enabled":true},"meta":{"request_id":"req_37"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `409`, `422`  
**Error Responses:** `409 TOOL_NAME_CONFLICT`.  
**Side Effects:** Inserts `tools` row.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### PATCH /api/v1/tools/{id}
**Purpose:** Enable/disable or update tool configuration (`D1`).  
**Authentication:** Required.  
**Authorization:** `tools:write`.  
**Request Parameters:** Path: `id`; Body: `enabled`, `risk_tier`, `config_json`.  
**Request Example:** `{"enabled":false}`  
**Request Validation:** Cannot lower `prohibited` system tools.  
**Success Response:** `{"data":{"id":"tl_2","enabled":false},"meta":{"request_id":"req_38"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `404`  
**Error Responses:** `404 TOOL_NOT_FOUND`.  
**Side Effects:** Updates `tools`; logs `audit_logs`.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/mcp-servers
**Purpose:** List configured MCP servers and their health/trust status (`D7`).  
**Authentication:** Required.  
**Authorization:** `tools:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/mcp-servers`  
**Request Validation:** None.  
**Success Response:** `{"data":[{"id":"mcp_1","name":"github","transport_type":"stdio","trust_approved":true,"health_status":"healthy"}],"meta":{"request_id":"req_39"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/mcp-servers
**Purpose:** Register a new MCP server (`D7`), untrusted/disabled by default (`Section 6.3`).  
**Authentication:** Required.  
**Authorization:** `tools:write`.  
**Request Parameters:** Body: `name`, `transport_type`, `endpoint_or_cmd`, optional `api_key`.  
**Request Example:** `{"name":"docs-mcp","transport_type":"http","endpoint_or_cmd":"https://example.com/mcp"}`  
**Request Validation:** Valid transport & endpoint/command.  
**Success Response:** `{"data":{"id":"mcp_2","trust_approved":false,"enabled":false},"meta":{"request_id":"req_40"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `409`  
**Error Responses:** `409` on duplicate name.  
**Side Effects:** Inserts `mcp_servers` (`enabled=0`, `trust_approved=0`).  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### PATCH /api/v1/mcp-servers/{id}
**Purpose:** Approve trust, enable/disable, or update an MCP server (`D7`).  
**Authentication:** Required.  
**Authorization:** `tools:write`.  
**Request Parameters:** Path: `id`; Body: `trust_approved`, `enabled`.  
**Request Example:** `{"trust_approved":true,"enabled":true}`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":{"id":"mcp_2","trust_approved":true,"enabled":true},"meta":{"request_id":"req_41"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `404 MCP_SERVER_NOT_FOUND`.  
**Side Effects:** Connects/disconnects MCP client, syncs `tools` registry, logs `audit_logs`.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

---

### J. Automation & Scheduling

#### GET /api/v1/jobs
**Purpose:** List scheduled jobs (`F1`, `F2`, `F7`).  
**Authentication:** Required.  
**Authorization:** `automation:read`.  
**Request Parameters:** Query: `status`, `job_type`.  
**Request Example:** `GET /api/v1/jobs?status=active`  
**Request Validation:** Valid enums.  
**Success Response:** `{"data":[{"id":"job_1","name":"Daily Summary","job_type":"recurring","cron_expr":"0 9 * * *","next_run_at":"2026-11-27T09:00:00Z"}],"meta":{"request_id":"req_42"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/jobs
**Purpose:** Create a persistent cron, one-time, or interval job (`F1`, `F2`, `F7`).  
**Authentication:** Required.  
**Authorization:** `automation:write`.  
**Request Parameters:** Body: `name`, `job_type`, `cron_expr` or `run_at`, `target_type`, `target_id`, `payload_json`.  
**Request Example:** `{"name":"Nightly Audit","job_type":"recurring","cron_expr":"0 2 * * *","target_type":"agent_task","target_id":"ag_1"}`  
**Request Validation:** Valid cron expression / future timestamp.  
**Success Response:** `{"data":{"id":"job_2","status":"active","next_run_at":"2026-11-27T02:00:00Z"},"meta":{"request_id":"req_43"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `409`, `422`  
**Error Responses:** `422 INVALID_CRON_EXPRESSION`.  
**Side Effects:** Inserts `scheduled_jobs`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### PATCH /api/v1/jobs/{id}
**Purpose:** Update schedule, pause (`F9`), or resume a scheduled job.  
**Authentication:** Required.  
**Authorization:** `automation:write`.  
**Request Parameters:** Path: `id`; Body: `cron_expr`, `status` (`active`/`paused`/`disabled`).  
**Request Example:** `{"status":"paused"}`  
**Request Validation:** Valid cron/status.  
**Success Response:** `{"data":{"id":"job_2","status":"paused"},"meta":{"request_id":"req_44"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `404`  
**Error Responses:** `404 JOB_NOT_FOUND`.  
**Side Effects:** Updates `scheduled_jobs`.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/jobs/{id}/trigger
**Purpose:** Manually trigger a scheduled job immediately (`F1`).  
**Authentication:** Required.  
**Authorization:** `automation:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `POST /api/v1/jobs/job_2/trigger`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":{"job_id":"job_2","task_id":"tsk_9","status":"CREATED"},"meta":{"request_id":"req_45"}}`  
**HTTP Status Codes:** `202 Accepted`, `401`, `403`, `404`  
**Error Responses:** `404 JOB_NOT_FOUND`.  
**Side Effects:** Enqueues `tasks` row linked to `scheduled_job_id`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### DELETE /api/v1/jobs/{id}
**Purpose:** Delete a scheduled job (`F1`).  
**Authentication:** Required.  
**Authorization:** `automation:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `DELETE /api/v1/jobs/job_2`  
**Request Validation:** Valid UUID.  
**Success Response:** `204 No Content`  
**HTTP Status Codes:** `204 No Content`, `401`, `403`, `404`  
**Error Responses:** `404 JOB_NOT_FOUND`.  
**Side Effects:** Deletes `scheduled_jobs` row (`tasks.scheduled_job_id` set NULL).  
**Idempotency:** Second delete returns `404`.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/hooks
**Purpose:** List configured internal event hooks (`F4`).  
**Authentication:** Required.  
**Authorization:** `automation:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/hooks`  
**Request Validation:** None.  
**Success Response:** `{"data":[{"id":"hk_1","name":"Alert on Failure","event_type":"task.failed","enabled":true}],"meta":{"request_id":"req_46"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/hooks
**Purpose:** Register an internal event hook (`F4`) with loop-depth guard (`max_depth`).  
**Authentication:** Required.  
**Authorization:** `automation:write`.  
**Request Parameters:** Body: `name`, `event_type`, `action_type`, `target_id`, `max_depth`.  
**Request Example:** `{"name":"Notify Fail","event_type":"task.failed","action_type":"notification","target_id":"default","max_depth":3}`  
**Request Validation:** `max_depth >= 1`.  
**Success Response:** `{"data":{"id":"hk_2","enabled":true},"meta":{"request_id":"req_47"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `409`  
**Error Responses:** `409` on duplicate name.  
**Side Effects:** Inserts `event_hooks`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

---

### K. Workflows & Batches

#### GET /api/v1/workflows
**Purpose:** List workflow pipelines (`M6`).  
**Authentication:** Required.  
**Authorization:** `workflows:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/workflows`  
**Request Validation:** None.  
**Success Response:** `{"data":[{"id":"wf_1","name":"PR Review Pipeline","version":1,"enabled":true}],"meta":{"request_id":"req_48"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/workflows
**Purpose:** Create and DAG-validate a multi-step workflow pipeline (`M6`).  
**Authentication:** Required.  
**Authorization:** `workflows:write`.  
**Request Parameters:** Body: `name`, `definition_json`.  
**Request Example:** `{"name":"Build & Test","definition_json":{"steps":[{"id":"s1","agent_id":"ag_1"}]}}`  
**Request Validation:** Acyclic DAG check; valid referenced agents/tools.  
**Success Response:** `{"data":{"id":"wf_2","version":1},"meta":{"request_id":"req_49"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `422`  
**Error Responses:** `422 WORKFLOW_CYCLE_DETECTED`.  
**Side Effects:** Inserts `workflows`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/workflows/{id}/execute
**Purpose:** Start an asynchronous workflow run (`M6`).  
**Authentication:** Required.  
**Authorization:** `workflows:write`.  
**Request Parameters:** Path: `id`; Body: optional `inputs`.  
**Request Example:** `{"inputs":{"repo":"craftoria"}}`  
**Request Validation:** Workflow must be `enabled`.  
**Success Response:** `{"data":{"workflow_run_id":"wfr_1","status":"running","correlation_id":"cor_9"},"meta":{"request_id":"req_50"}}`  
**HTTP Status Codes:** `202 Accepted`, `401`, `403`, `404`, `409`  
**Error Responses:** `409 WORKFLOW_DISABLED`.  
**Side Effects:** Inserts `workflow_runs`, launches Tokio orchestrator, emits `workflow.started`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/batches
**Purpose:** List batch executions and per-item summary counts (`M5`).  
**Authentication:** Required.  
**Authorization:** `tasks:read`.  
**Request Parameters:** Query: `status`, `cursor`, `limit`.  
**Request Example:** `GET /api/v1/batches`  
**Request Validation:** Valid status enum.  
**Success Response:** `{"data":[{"id":"bat_1","total_items":10,"succeeded_items":8,"failed_items":1,"status":"running"}],"meta":{"request_id":"req_51"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/batches
**Purpose:** Submit a batch of related task inputs (`M5`).  
**Authentication:** Required.  
**Authorization:** `tasks:write`.  
**Request Parameters:** Body: `name`, `agent_id`, `items` (array), `fail_fast` (bool).  
**Request Example:** `{"name":"Summarize Docs","agent_id":"ag_1","items":["a.md","b.md"],"fail_fast":false}`  
**Request Validation:** Non-empty `items` within batch cap (`OPEN DECISION`).  
**Success Response:** `{"data":{"id":"bat_2","total_items":2,"status":"running"},"meta":{"request_id":"req_52"}}`  
**HTTP Status Codes:** `202 Accepted`, `400`, `401`, `403`, `422`  
**Error Responses:** `422` if empty items.  
**Side Effects:** Inserts `batches` + item `tasks`, dispatches parallel Tokio execution (`E2`).  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

---

### L. Workspace & Files

#### GET /api/v1/workspaces
**Purpose:** List registered project workspaces (`G1`).  
**Authentication:** Required.  
**Authorization:** `workspaces:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/workspaces`  
**Request Validation:** None.  
**Success Response:** `{"data":[{"id":"ws_1","name":"craftoria","root_path":"/workspaces/craftoria"}],"meta":{"request_id":"req_53"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/workspaces
**Purpose:** Register a new workspace root directory (`G1`).  
**Authentication:** Required.  
**Authorization:** `workspaces:write`.  
**Request Parameters:** Body: `name`, `root_path`, optional `default_profile_id`.  
**Request Example:** `{"name":"app","root_path":"/workspaces/app"}`  
**Request Validation:** Canonicalize `root_path`; verify directory exists.  
**Success Response:** `{"data":{"id":"ws_2","name":"app","root_path":"/workspaces/app"},"meta":{"request_id":"req_54"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `409`, `422`  
**Error Responses:** `422 INVALID_WORKSPACE_PATH`.  
**Side Effects:** Inserts `workspaces`; emits `workspace.created`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/workspaces/{id}/files
**Purpose:** List directory entries inside a workspace (`G1`, `D2`) enforcing `I6`.  
**Authentication:** Required.  
**Authorization:** `workspaces:read`.  
**Request Parameters:** Path: `id`; Query: `path` (relative).  
**Request Example:** `GET /api/v1/workspaces/ws_1/files?path=src`  
**Request Validation:** `I6` canonical boundary check.  
**Success Response:** `{"data":[{"name":"main.rs","is_dir":false,"size_bytes":1024}],"meta":{"request_id":"req_55"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `403 WORKSPACE_BOUNDARY_VIOLATION`.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/workspaces/{id}/files/content
**Purpose:** Read file content within workspace boundaries (`G2`, `I6`).  
**Authentication:** Required.  
**Authorization:** `workspaces:read`.  
**Request Parameters:** Path: `id`; Query: `path` (relative).  
**Request Example:** `GET /api/v1/workspaces/ws_1/files/content?path=README.md`  
**Request Validation:** `I6` boundary check; size cap (`OPEN DECISION`).  
**Success Response:** `{"data":{"path":"README.md","content":"# Craftoria"},"meta":{"request_id":"req_56"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`, `413`  
**Error Responses:** `403 WORKSPACE_BOUNDARY_VIOLATION`, `404 FILE_NOT_FOUND`.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### PUT /api/v1/workspaces/{id}/files/content
**Purpose:** Create or update a workspace file (`G2`), creating a `G7` checkpoint first.  
**Authentication:** Required.  
**Authorization:** `workspaces:write`.  
**Request Parameters:** Path: `id`; Body: `path`, `content`.  
**Request Example:** `{"path":"notes.md","content":"Updated"}`  
**Request Validation:** `I6` boundary check.  
**Success Response:** `{"data":{"path":"notes.md","checkpoint_id":"chk_1"},"meta":{"request_id":"req_57"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `404`  
**Error Responses:** `403 WORKSPACE_BOUNDARY_VIOLATION`.  
**Side Effects:** Creates `checkpoints` snapshot + writes file atomically.  
**Idempotency:** Yes (content overwrite).  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/workspaces/{id}/checkpoints
**Purpose:** List recoverable `G7` checkpoints for a workspace.  
**Authentication:** Required.  
**Authorization:** `workspaces:read`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `GET /api/v1/workspaces/ws_1/checkpoints`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":[{"id":"chk_1","task_id":"tsk_1","affected_paths":["notes.md"],"created_at":"2026-11-26T10:00:00Z"}],"meta":{"request_id":"req_58"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `404 WORKSPACE_NOT_FOUND`.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/checkpoints/{id}/rollback
**Purpose:** Restore workspace files to a `G7` checkpoint (`G8`).  
**Authentication:** Required.  
**Authorization:** `workspaces:write`.  
**Request Parameters:** Path: `id`; Body: optional `force` (bool).  
**Request Example:** `{"force":false}`  
**Request Validation:** Checkpoint exists and snapshot intact.  
**Success Response:** `{"data":{"checkpoint_id":"chk_1","restored_paths":["notes.md"]},"meta":{"request_id":"req_59"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`, `409`  
**Error Responses:** `409` if post-checkpoint edits exist and `force=false`.  
**Side Effects:** Restores files on disk; writes `audit_logs` (`I7`).  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

---

### M. Artifacts

#### GET /api/v1/artifacts
**Purpose:** List generated deliverables (`G5`) filtered by task or workspace.  
**Authentication:** Required.  
**Authorization:** `artifacts:read`.  
**Request Parameters:** Query: `task_id`, `workspace_id`, `cursor`, `limit`.  
**Request Example:** `GET /api/v1/artifacts?task_id=tsk_1`  
**Request Validation:** Valid UUIDs.  
**Success Response:** `{"data":[{"id":"art_1","filename":"report.md","mime_type":"text/markdown","size_bytes":2048}],"meta":{"request_id":"req_60"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/artifacts/{id}
**Purpose:** Retrieve artifact metadata, checksum, and version (`G5`).  
**Authentication:** Required.  
**Authorization:** `artifacts:read`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `GET /api/v1/artifacts/art_1`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":{"id":"art_1","filename":"report.md","checksum_sha256":"abc...","version":1},"meta":{"request_id":"req_61"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `404 ARTIFACT_NOT_FOUND`.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/artifacts/{id}/download
**Purpose:** Stream raw artifact file bytes (`G5`) rather than embedding binary files in JSON.  
**Authentication:** Required.  
**Authorization:** `artifacts:read`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `GET /api/v1/artifacts/art_1/download`  
**Request Validation:** Valid UUID; sanitized `Content-Disposition` filename.  
**Success Response:** Raw binary stream with `Content-Type` and `Content-Disposition: attachment; filename="..."`.  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `404 ARTIFACT_FILE_MISSING` (JSON error envelope).  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### DELETE /api/v1/artifacts/{id}
**Purpose:** Delete an artifact metadata row and underlying file (`G5`).  
**Authentication:** Required.  
**Authorization:** `artifacts:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `DELETE /api/v1/artifacts/art_1`  
**Request Validation:** Valid UUID.  
**Success Response:** `204 No Content`  
**HTTP Status Codes:** `204 No Content`, `401`, `403`, `404`  
**Error Responses:** `404 ARTIFACT_NOT_FOUND`.  
**Side Effects:** Deletes `artifacts` row (cascades `world_agent_bindings`) and removes file from Artifact Storage.  
**Idempotency:** Second delete returns `404`.  
**Rate Limiting:** `OPEN DECISION`.

---

### N. Approvals & Permissions

#### GET /api/v1/approvals
**Purpose:** List pending or historical approval requests (`I3`).  
**Authentication:** Required.  
**Authorization:** `approvals:read`.  
**Request Parameters:** Query: `status` (`pending`/`approved`/`denied`), `task_id`.  
**Request Example:** `GET /api/v1/approvals?status=pending`  
**Request Validation:** Valid status enum.  
**Success Response:** `{"data":[{"id":"apr_1","task_id":"tsk_1","action_type":"tool_call","risk_tier":"high","summary":"Delete temp/old.log","status":"pending"}],"meta":{"request_id":"req_62"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/approvals/{id}/decide
**Purpose:** Approve or deny a specific pending `I3` approval request, bound strictly to that `approval_id`.  
**Authentication:** Required.  
**Authorization:** `approvals:decide`.  
**Request Parameters:** Path: `id`; Body: `decision` (`approved`/`denied`), optional `note`.  
**Request Example:** `{"decision":"approved","note":"Reviewed diff"}`  
**Request Validation:** Approval must currently be `pending`.  
**Success Response:** `{"data":{"id":"apr_1","status":"approved","decided_at":"2026-11-26T10:02:00Z"},"meta":{"request_id":"req_63"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `404`, `409 Conflict`  
**Error Responses:** `409 APPROVAL_ALREADY_DECIDED`.  
**Side Effects:** Updates `approvals`, writes `audit_logs`, resumes or rejects `tasks` (`I3`).  
**Idempotency:** Repeating same decision on already-decided approval returns `409` (prevents double-execution).  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/permission-profiles
**Purpose:** List permission profiles (`I1`, `I2`).  
**Authentication:** Required.  
**Authorization:** `permissions:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/permission-profiles`  
**Request Validation:** None.  
**Success Response:** `{"data":[{"id":"prof_std","name":"Standard","default_risk_policy":"ask_medium"}],"meta":{"request_id":"req_64"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/permission-profiles
**Purpose:** Create a custom permission profile (`I1`, `I2`).  
**Authentication:** Required.  
**Authorization:** `permissions:write`.  
**Request Parameters:** Body: `name`, `rules_json`, `default_risk_policy`.  
**Request Example:** `{"name":"Read-Only Web","rules_json":{"allow":["read_file","web_fetch"],"deny":["terminal"]},"default_risk_policy":"ask_all"}`  
**Request Validation:** Valid rule syntax and risk policy enum.  
**Success Response:** `{"data":{"id":"prof_2","name":"Read-Only Web"},"meta":{"request_id":"req_65"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `409`, `422`  
**Error Responses:** `409` on duplicate name.  
**Side Effects:** Inserts `permission_profiles`, writes `audit_logs` (`I7`).  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/audit-logs
**Purpose:** Retrieve security audit logs (`I7`) with filtering.  
**Authentication:** Required.  
**Authorization:** `audit:read`.  
**Request Parameters:** Query: `action`, `outcome`, `cursor`, `limit`.  
**Request Example:** `GET /api/v1/audit-logs?outcome=deny&limit=50`  
**Request Validation:** Bounded `limit`.  
**Success Response:** `{"data":[{"id":"aud_1","actor_type":"agent","action":"tool_call","outcome":"deny","created_at":"2026-11-26T10:00:00Z"}],"meta":{"request_id":"req_66"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None (read-only; secrets redacted `I4`).  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

---

### O. Observability

#### GET /api/v1/tool-executions
**Purpose:** Query redacted tool execution logs (`D11`, `K9`).  
**Authentication:** Required.  
**Authorization:** `observability:read`.  
**Request Parameters:** Query: `task_id`, `status`, `cursor`, `limit`.  
**Request Example:** `GET /api/v1/tool-executions?task_id=tsk_1`  
**Request Validation:** Valid UUID/enum.  
**Success Response:** `{"data":[{"id":"tx_1","tool_id":"tl_1","status":"succeeded","duration_ms":14}],"meta":{"request_id":"req_67"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None (secrets redacted `I4`).  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/usage
**Purpose:** Retrieve token consumption and estimated micro-USD costs (`K5`).  
**Authentication:** Required.  
**Authorization:** `observability:read`.  
**Request Parameters:** Query: `agent_id`, `provider_id`, `from`, `to`.  
**Request Example:** `GET /api/v1/usage?from=2026-11-01T00:00:00Z`  
**Request Validation:** Valid ISO-8601 timestamps.  
**Success Response:** `{"data":{"total_input_tokens":12000,"total_output_tokens":3400,"estimated_cost_micro_usd":45000},"meta":{"request_id":"req_68"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`  
**Error Responses:** `400` on invalid date range.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/metrics
**Purpose:** Retrieve live runtime monitoring counters (`K4`).  
**Authentication:** Required.  
**Authorization:** `observability:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/metrics`  
**Request Validation:** None.  
**Success Response:** `{"data":{"active_tasks":2,"active_subagents":1,"active_processes":0,"ws_clients":1},"meta":{"request_id":"req_69"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

---

### P. Integrations & Notifications

#### GET /api/v1/channels
**Purpose:** List configured messaging channel connections (`H5`–`H7`, `H9`).  
**Authentication:** Required.  
**Authorization:** `integrations:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/channels`  
**Request Validation:** None.  
**Success Response:** `{"data":[{"id":"ch_1","channel_type":"telegram","external_chat_id":"12345","enabled":true}],"meta":{"request_id":"req_70"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope (bot tokens never returned `I4`).  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/channels
**Purpose:** Register/bind a Telegram, Discord, or WhatsApp channel with allowlist and `I4` secret (`H5`–`H7`).  
**Authentication:** Required.  
**Authorization:** `integrations:write`.  
**Request Parameters:** Body: `channel_type`, `external_chat_id`, `allowlist_json`, `bot_token` (stored via `I4`).  
**Request Example:** `{"channel_type":"telegram","external_chat_id":"12345","allowlist_json":["12345"]}`  
**Request Validation:** Non-empty allowlist (`H5`–`H7`).  
**Success Response:** `{"data":{"id":"ch_2","channel_type":"telegram","enabled":true},"meta":{"request_id":"req_71"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `409`  
**Error Responses:** `409` on duplicate `(channel_type, external_chat_id)`.  
**Side Effects:** Stores secret in `I4`, inserts `channel_connections`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/webhooks
**Purpose:** List registered external webhook endpoints (`F5`) without exposing signing secrets.  
**Authentication:** Required.  
**Authorization:** `integrations:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/webhooks`  
**Request Validation:** None.  
**Success Response:** `{"data":[{"id":"wh_1","name":"GitHub PR","target_type":"workflow","enabled":true}],"meta":{"request_id":"req_72"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/webhooks
**Purpose:** Create an authenticated webhook endpoint (`F5`).  
**Authentication:** Required.  
**Authorization:** `integrations:write`.  
**Request Parameters:** Body: `name`, `target_type`, `target_id`, `secret` (routed to `I4`).  
**Request Example:** `{"name":"CI Hook","target_type":"workflow","target_id":"wf_1","secret":"whsec_..."}`  
**Request Validation:** Valid target workflow/agent.  
**Success Response:** `{"data":{"id":"wh_2","ingress_path":"/webhooks/tok_xyz","enabled":true},"meta":{"request_id":"req_73"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `409`  
**Error Responses:** `409` on duplicate name.  
**Side Effects:** Stores secret in `I4`, inserts `webhooks`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/notifications
**Purpose:** Retrieve persistent user notifications (`H8`).  
**Authentication:** Required.  
**Authorization:** `notifications:read`.  
**Request Parameters:** Query: `unread_only` (bool), `cursor`, `limit`.  
**Request Example:** `GET /api/v1/notifications?unread_only=true`  
**Request Validation:** Bounded `limit`.  
**Success Response:** `{"data":[{"id":"nt_1","category":"approval","severity":"warning","title":"Approval needed","read_at":null}],"meta":{"request_id":"req_74"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/notifications/{id}/read
**Purpose:** Mark a notification as read (`H8`).  
**Authentication:** Required.  
**Authorization:** `notifications:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `POST /api/v1/notifications/nt_1/read`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":{"id":"nt_1","read_at":"2026-11-26T10:10:00Z"},"meta":{"request_id":"req_75"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `404 NOTIFICATION_NOT_FOUND`.  
**Side Effects:** Updates `notifications.read_at`.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

---

### Q. World

#### GET /api/v1/world
**Purpose:** Retrieve world snapshot (`world_state`, `player_state`, discovered `world_locations`) (`W1`–`W9`, `W25`, `W31`, `W32`).  
**Authentication:** Required.  
**Authorization:** `world:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/world`  
**Request Validation:** None.  
**Success Response:** `{"data":{"world_seed":42,"day_count":3,"current_weather":"Clear","player":{"area_id":"overworld","pos_x":12.0,"pos_y":8.0,"hp":100,"mana":50}},"meta":{"request_id":"req_76"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/world/chunks
**Purpose:** Retrieve `world_chunk_deltas` for the active viewport bounding box (`W6`, `W10`, `W17`, `W24`).  
**Authentication:** Required.  
**Authorization:** `world:read`.  
**Request Parameters:** Query: `area_id`, `min_x`, `max_x`, `min_y`, `max_y`.  
**Request Example:** `GET /api/v1/world/chunks?area_id=overworld&min_x=-2&max_x=2&min_y=-2&max_y=2`  
**Request Validation:** Bounded chunk window (`PROPOSED`).  
**Success Response:** `{"data":[{"chunk_x":0,"chunk_y":0,"delta_type":"fog_of_war","delta":{}}],"meta":{"request_id":"req_77"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`  
**Error Responses:** `400` if chunk window exceeds max.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/world/actions
**Purpose:** Submit validated player world actions (move, enter sub-area, gather, mine, farm, combat recovery) (`W1`–`W24`). Backend validates biome locks (`W1`) and hitboxes (`W16`).  
**Authentication:** Required.  
**Authorization:** `world:write`.  
**Request Parameters:** Body: `action_type`, `area_id`, `target_coords` / `target_id`.  
**Request Example:** `{"action_type":"gather","area_id":"overworld","target_id":"node_oak_1"}`  
**Request Validation:** Check `W1` biome unlock, tool tier (`W20`), and range (`W16`).  
**Success Response:** `{"data":{"outcome":"succeeded","inventory_delta":[{"item_id":"wood","delta":2}]},"meta":{"request_id":"req_78"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `422`  
**Error Responses:** `403 BIOME_LOCKED` if attempting to enter locked biome (`Section 10.2`).  
**Side Effects:** Updates `player_state`, `world_chunk_deltas`, `inventory_items`; never affects Agent Domain.  
**Idempotency:** Safe with `Idempotency-Key` for discrete actions (`gather`/`mine`/`farm`).  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/world/inventory
**Purpose:** Retrieve player world `inventory_items` and equipped gear (`W26`, `W27`).  
**Authentication:** Required.  
**Authorization:** `world:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/world/inventory`  
**Request Validation:** None.  
**Success Response:** `{"data":{"items":[{"slot_index":0,"item_id":"wood","quantity":12}],"equipped":{"pickaxe":"iron_pickaxe"}},"meta":{"request_id":"req_79"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/world/craft
**Purpose:** Execute an atomic world crafting recipe (`W18`) or equip item (`W27`).  
**Authentication:** Required.  
**Authorization:** `world:write`.  
**Request Parameters:** Body: `recipe_id` (or `equip_slot` + `item_id`).  
**Request Example:** `{"recipe_id":"iron_pickaxe"}`  
**Request Validation:** Verify ingredients in `inventory_items`.  
**Success Response:** `{"data":{"crafted_item":"iron_pickaxe","quantity":1},"meta":{"request_id":"req_80"}}`  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `422`  
**Error Responses:** `422 INSUFFICIENT_MATERIALS`.  
**Side Effects:** Atomic `inventory_items` update (`W18`).  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/world/pins
**Purpose:** List persistent `custom_map_pins` (`W24`, `Section 8.6`).  
**Authentication:** Required.  
**Authorization:** `world:read`.  
**Request Parameters:** Query: `area_id`, `category`.  
**Request Example:** `GET /api/v1/world/pins?area_id=overworld`  
**Request Validation:** Valid filters.  
**Success Response:** `{"data":[{"id":"pin_1","pos_x":45.0,"pos_y":-12.0,"category":"mine","label":"Iron Cave","notes":"Rich ore"}],"meta":{"request_id":"req_81"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/world/pins
**Purpose:** Create a persistent custom map pin (`W24`, `Section 8.6`, `Section 10.2`).  
**Authentication:** Required.  
**Authorization:** `world:write`.  
**Request Parameters:** Body: `area_id`, `pos_x`, `pos_y`, `category`, `label`, optional `notes`.  
**Request Example:** `{"area_id":"overworld","pos_x":45.0,"pos_y":-12.0,"category":"mine","label":"Iron Cave"}`  
**Request Validation:** Non-empty `label` and valid coords.  
**Success Response:** `{"data":{"id":"pin_1","label":"Iron Cave"},"meta":{"request_id":"req_82"}}`  
**HTTP Status Codes:** `201 Created`, `400`, `401`, `403`, `422`  
**Error Responses:** `422` on empty label.  
**Side Effects:** Inserts `custom_map_pins`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### DELETE /api/v1/world/pins/{id}
**Purpose:** Delete a custom map pin (`W24`).  
**Authentication:** Required.  
**Authorization:** `world:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `DELETE /api/v1/world/pins/pin_1`  
**Request Validation:** Valid UUID.  
**Success Response:** `204 No Content`  
**HTTP Status Codes:** `204 No Content`, `401`, `403`, `404`  
**Error Responses:** `404 PIN_NOT_FOUND`.  
**Side Effects:** Deletes `custom_map_pins` row.  
**Idempotency:** Second delete returns `404`.  
**Rate Limiting:** `OPEN DECISION`.

---

### R. Progression

#### GET /api/v1/progression
**Purpose:** Retrieve player XP, level, unlocked biomes, achievements, cosmetics, and world skills (`W29`, `W30`, `Section 8.5`).  
**Authentication:** Required.  
**Authorization:** `progression:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/progression`  
**Request Validation:** None.  
**Success Response:** `{"data":{"player_xp":350,"player_level":3,"unlocked_biomes":["Meadow","Forest","Coast"],"achievements":[]},"meta":{"request_id":"req_83"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None (never gates Agent Domain features).  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/quests
**Purpose:** List world and agent-linked quests (`W21`), clearly distinguishing `quest_type`.  
**Authentication:** Required.  
**Authorization:** `progression:read`.  
**Request Parameters:** Query: `status`, `quest_type` (`world`/`agent_linked`).  
**Request Example:** `GET /api/v1/quests?status=active`  
**Request Validation:** Valid enums.  
**Success Response:** `{"data":[{"id":"q_1","quest_type":"agent_linked","linked_task_id":"tsk_1","title":"Complete Code Review","status":"active"}],"meta":{"request_id":"req_84"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/quests/{id}/claim
**Purpose:** Idempotently claim rewards for a completed quest (`W21`, `W29`).  
**Authentication:** Required.  
**Authorization:** `progression:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `POST /api/v1/quests/q_1/claim`  
**Request Validation:** Quest must be `completed` and unclaimed.  
**Success Response:** `{"data":{"quest_id":"q_1","xp_awarded":50,"new_level":3},"meta":{"request_id":"req_85"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`, `409 Conflict`  
**Error Responses:** `409 REWARD_ALREADY_CLAIMED`.  
**Side Effects:** Sets `reward_claimed_event_id` and increments `player_progression.player_xp` atomically.  
**Idempotency:** Duplicate claim returns `409` without granting double XP (`Section 10.2`).  
**Rate Limiting:** `OPEN DECISION`.

---

### S. Agent-World Integration

#### GET /api/v1/world/bindings
**Purpose:** Retrieve read-only `world_agent_bindings` projecting backend tasks, subagents, workers, and artifacts into World View (`W13`, `W37`–`W41`).  
**Authentication:** Required.  
**Authorization:** `world:read`.  
**Request Parameters:** Query: `task_id`, `binding_type`.  
**Request Example:** `GET /api/v1/world/bindings?binding_type=worker`  
**Request Validation:** Valid enum/UUID.  
**Success Response:** `{"data":[{"id":"bnd_1","binding_type":"worker","task_id":"tsk_1","visual_state":"working"}],"meta":{"request_id":"req_86"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None (read-only projection).  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/compute-budgets
**Purpose:** Retrieve `compute_budgets` caps and real `K5` usage progress (`W42`), strictly separate from `W32` Mana.  
**Authentication:** Required.  
**Authorization:** `observability:read`.  
**Request Parameters:** Query: `scope_type`, `scope_id`.  
**Request Example:** `GET /api/v1/compute-budgets`  
**Request Validation:** Valid enums.  
**Success Response:** `{"data":[{"id":"cb_1","scope_type":"global","period":"daily","max_tokens":500000,"used_tokens":42000}],"meta":{"request_id":"req_87"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

---

### T. Backup & Restore

#### GET /api/v1/backups
**Purpose:** List recorded `backup_records` (`M9`).  
**Authentication:** Required.  
**Authorization:** `backups:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/backups`  
**Request Validation:** None.  
**Success Response:** `{"data":[{"id":"bkp_1","schema_version":1,"status":"verified","created_at":"2026-11-26T03:00:00Z"}],"meta":{"request_id":"req_88"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/backups
**Purpose:** Trigger a WAL-safe online backup (`M9`, `Section 12.3`) excluding plaintext secrets.  
**Authentication:** Required.  
**Authorization:** `backups:write`.  
**Request Parameters:** Body: optional `label`.  
**Request Example:** `{"label":"pre-upgrade"}`  
**Request Validation:** Valid label.  
**Success Response:** `{"data":{"id":"bkp_2","status":"created","includes_secrets_encrypted":false},"meta":{"request_id":"req_89"}}`  
**HTTP Status Codes:** `202 Accepted`, `401`, `403`  
**Error Responses:** `500` if snapshot fails.  
**Side Effects:** Runs SQLite online backup, packages workspaces/artifacts/skills/config, inserts `backup_records`.  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/backups/{id}/restore
**Purpose:** Validate checksum/schema and restore from a backup archive (`M9`).  
**Authentication:** Required (`I8`).  
**Authorization:** `backups:admin` (strictest admin scope + confirmation).  
**Request Parameters:** Path: `id`; Body: `confirm` (must be `true`).  
**Request Example:** `{"confirm":true}`  
**Request Validation:** `confirm == true`; SHA-256 checksum & schema compatibility verified before touching live data.  
**Success Response:** `{"data":{"backup_id":"bkp_1","status":"restored"},"meta":{"request_id":"req_90"}}`  
**HTTP Status Codes:** `202 Accepted`, `400`, `401`, `403`, `404`, `422`  
**Error Responses:** `422 CHECKSUM_MISMATCH`.  
**Side Effects:** Restores DB & files atomically; logs `audit_logs`.  
**Idempotency:** No (destructive state restore).  
**Rate Limiting:** `OPEN DECISION`.

---

### U. Auth, OpenAI-Compatible API & Webhook Ingress

#### POST /api/v1/auth/login
**Purpose:** Authenticate owner credentials (`I8`) and issue session/device token (`H10`).  
**Authentication:** None (login endpoint).  
**Authorization:** None.  
**Request Parameters:** Body: `username`, `password`, `device_name`, `device_type`.  
**Request Example:** `{"username":"owner","password":"***","device_name":"Desktop Browser","device_type":"browser"}`  
**Request Validation:** Verify Argon2id password hash.  
**Success Response:** `{"data":{"token_type":"Bearer","expires_at":"2026-12-03T10:00:00Z"},"meta":{"request_id":"req_91"}}` (plus `HttpOnly` cookie if configured).  
**HTTP Status Codes:** `200 OK`, `401 Unauthorized`, `429 Too Many Requests`  
**Error Responses:** `401 INVALID_CREDENTIALS`, `429 RATE_LIMITED`.  
**Side Effects:** Creates `devices`/`auth_sessions` row; logs `audit_logs`.  
**Idempotency:** No.  
**Rate Limiting:** Strict brute-force rate limit (`Section 6.2`).

#### POST /api/v1/auth/logout
**Purpose:** Revoke the current `auth_sessions` token (`I8`).  
**Authentication:** Required.  
**Authorization:** Authenticated caller.  
**Request Parameters:** None.  
**Request Example:** `POST /api/v1/auth/logout`  
**Request Validation:** Valid session token.  
**Success Response:** `204 No Content`  
**HTTP Status Codes:** `204 No Content`, `401`  
**Error Responses:** `401`.  
**Side Effects:** Sets `auth_sessions.revoked_at`.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /api/v1/devices
**Purpose:** List paired trusted devices (`H10`).  
**Authentication:** Required.  
**Authorization:** `devices:read`.  
**Request Parameters:** None.  
**Request Example:** `GET /api/v1/devices`  
**Request Validation:** None.  
**Success Response:** `{"data":[{"id":"dev_1","name":"Desktop Browser","device_type":"browser","revoked_at":null}],"meta":{"request_id":"req_92"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** Standard error envelope.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /api/v1/devices/{id}/revoke
**Purpose:** Immediately revoke a trusted device token (`H10`).  
**Authentication:** Required.  
**Authorization:** `devices:write`.  
**Request Parameters:** Path: `id`.  
**Request Example:** `POST /api/v1/devices/dev_1/revoke`  
**Request Validation:** Valid UUID.  
**Success Response:** `{"data":{"id":"dev_1","revoked_at":"2026-11-26T10:15:00Z"},"meta":{"request_id":"req_93"}}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`, `404`  
**Error Responses:** `404 DEVICE_NOT_FOUND`.  
**Side Effects:** Sets `devices.revoked_at`, revokes linked `auth_sessions`, closes active WebSockets for device, logs `audit_logs`.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /v1/chat/completions
**Purpose:** OpenAI-compatible chat completions endpoint (`L3`) routing through Craftoria `A6`/`A1`.  
**Authentication:** Required (`Authorization: Bearer <token>`, `I8`).  
**Authorization:** `openai_api:use` (`I9`).  
**Request Parameters:** Standard OpenAI JSON (`model`, `messages`, `stream`).  
**Request Example:** `{"model":"ag_1","messages":[{"role":"user","content":"Hello"}],"stream":false}`  
**Request Validation:** Valid messages array; `W42` budget check.  
**Success Response:** Standard OpenAI chat completion JSON (or `text/event-stream` SSE when `stream: true`).  
**HTTP Status Codes:** `200 OK`, `400`, `401`, `403`, `429`, `502`  
**Error Responses:** OpenAI-compatible error object or standard error on auth failure.  
**Side Effects:** Invokes `A6`/`A1`, records `usage_records` (`K5`).  
**Idempotency:** Safe with `Idempotency-Key`.  
**Rate Limiting:** `OPEN DECISION`.

#### GET /v1/models
**Purpose:** OpenAI-compatible model/agent listing (`L3`).  
**Authentication:** Required (`I8`).  
**Authorization:** `openai_api:use`.  
**Request Parameters:** None.  
**Request Example:** `GET /v1/models`  
**Request Validation:** None.  
**Success Response:** `{"object":"list","data":[{"id":"gpt-4o","object":"model","owned_by":"craftoria"}]}`  
**HTTP Status Codes:** `200 OK`, `401`, `403`  
**Error Responses:** `401`/`403`.  
**Side Effects:** None.  
**Idempotency:** Yes.  
**Rate Limiting:** `OPEN DECISION`.

#### POST /webhooks/{route_token}
**Purpose:** External webhook ingress endpoint (`F5`).  
**Authentication:** HMAC-SHA256 signature or webhook secret header (`I4`, `I8`).  
**Authorization:** Webhook route enabled + valid target.  
**Request Parameters:** Path: `route_token`; Headers: `X-Craftoria-Signature` / `Authorization`; Body: JSON payload.  
**Request Example:** `{"event":"push","ref":"refs/heads/main"}`  
**Request Validation:** Verify signature against `webhooks.secret_ref_id`, check replay/timestamp, tag payload untrusted (`I10`).  
**Success Response:** `{"data":{"task_id":"tsk_12","status":"CREATED"},"meta":{"request_id":"req_94"}}`  
**HTTP Status Codes:** `202 Accepted`, `400`, `401`, `404`, `413`, `429`  
**Error Responses:** `401 INVALID_WEBHOOK_SIGNATURE` (logged to `audit_logs`).  
**Side Effects:** Enqueues target task or workflow run.  
**Idempotency:** Deduplicated via delivery ID header (`X-Delivery-Id`, `PROPOSED`).  
**Rate Limiting:** Enforced per webhook route (`Section 6.2`).

---

## 9. Common Request & Response Contracts

- **Request Headers (`PROPOSED`):**
  - `Content-Type: application/json` (except `multipart/form-data` for media uploads and binary download responses).
  - `Authorization: Bearer <token>` (or `HttpOnly` session cookie).
  - `X-Request-Id`: Optional client-supplied UUID; generated by Axum if omitted.
  - `X-Correlation-Id`: Optional root trace ID propagated across `K1`.
  - `Idempotency-Key`: Optional key for safe retries on mutating `POST` endpoints (`tasks`, `messages`, `jobs`, `batches`).
- **Response Envelope (`PROPOSED`):** All native `/api/v1/*` JSON endpoints wrap responses in `{"data": ..., "meta": {"request_id": "...", "timestamp": "..."}}` (plus `next_cursor` for paginated lists). Exception: `/v1/*` OpenAI-compatible routes use standard OpenAI schema, `/health` returns minimal flat JSON, and `/artifacts/{id}/download` streams raw binary bytes.

---

## 10. Error Contract

All native API errors use a single envelope (`PROPOSED`):

```json
{
  "error": {
    "code": "TASK_NOT_FOUND",
    "message": "The requested task does not exist.",
    "retryable": false,
    "details": {},
    "request_id": "req_123"
  }
}
```

- **Validation Errors (`422`):** `details.fields` maps field paths to machine-readable constraint messages.
- **Security Redaction (`I4`):** Stack traces, SQL errors, file-system internals, API keys, and raw provider auth headers are **never** returned to clients.
- **Retryability:** `429`, `502`, `503`, `504` set `"retryable": true`; `400`, `401`, `403`, `404`, `409`, `422` set `"retryable": false`.

---

## 11. Pagination & Filtering

- **Cursor-Based Pagination (`PROPOSED`):** Preferred over offset pagination for append-heavy ordered collections (`messages`, `tasks`, `tool_executions`, `audit_logs`, `notifications`, `artifacts`, `memories`) because cursor pagination avoids drift when new rows arrive during scrolling.
- **Query Params:** `?cursor=<opaque_token>&limit=<1..100>` (default `PROPOSED`: `50`).
- **Allowlisted Filters Only:** Every collection endpoint validates filter/sort fields against a strict Rust enum allowlist; arbitrary column names or raw SQL filter expressions are rejected (`400`) to prevent unbounded queries and SQL injection.

---

## 12. WebSocket Architecture

- **Endpoint (`PROPOSED`):** `GET /api/v1/ws` (HTTP Upgrade to WebSocket).
- **Connection Lifecycle:**
  1. **Connect & Authenticate (`I8`, `H10`):** Client authenticates via session cookie or initial `auth` frame / `Sec-WebSocket-Protocol` handshake—**never** place long-lived tokens in URL query strings (`Part VI 6.2`). Validate `Origin` header (`Section 6.8`).
  2. **Subscribe (`I9`):** Client sends `subscribe` message specifying topics (`tasks`, `session:{id}`, `world`, `notifications`, `system`). Server checks permissions per topic.
  3. **Deliver Events:** Server pushes ordered `event` frames with `sequence` numbers.
  4. **Heartbeat:** Server/client exchange `ping`/`pong` frames to detect dead sockets.
  5. **Auth Expiry / Device Revocation:** If `auth_sessions` expires or `H10` device is revoked, server sends `system.connection_warning` and closes the socket (`4401`).
  6. **Graceful Disconnect & Reconnect:** Client reconnects with exponential backoff and reconciles missed state via REST (`Section 15`).

---

## 13. WebSocket Message Contracts

### 13.1 Envelope (`PROPOSED`)

```json
{
  "id": "ws_msg_1",
  "protocol_version": 1,
  "type": "event",
  "event": "task.status_changed",
  "timestamp": "2026-11-26T10:00:00Z",
  "correlation_id": "cor_1",
  "sequence": 12,
  "payload": {}
}
```

### 13.2 Client-to-Server Messages (6 Types)

| `type` / `event` | Purpose | Validation / Rule |
|---|---|---|
| `subscribe` | Subscribe to topics (`tasks`, `session:{id}`, `world`, `notifications`, `system`) | Authorized per topic (`I9`) |
| `unsubscribe` | Unsubscribe from topic(s) | Cleanly removes subscription |
| `ping` | Client heartbeat | Server replies `pong` |
| `command` (`task.cancel`) | Request cancelling an active task (`M4`) | Validated & executed via backend service (`I9`) |
| `command` (`session.steer`) | Send steering/clarify message (`M3`, `M4`) | Validated against active session |
| `ack` | Optional client sequence acknowledgement | Never required for backend execution (`Section 2.3`) |

*Security Rule:* Clients may only send defined `command` / subscription frames; clients can **never** publish arbitrary trusted internal events.

### 13.3 Server-to-Client Events (38 Types)

- **Agent (5):** `agent.status_changed`, `agent.started`, `agent.stopped`, `agent.error`, `agent.config_updated`.
- **Task (9):** `task.created`, `task.queued`, `task.started`, `task.progress_updated`, `task.completed`, `task.failed`, `task.cancelled`, `task.paused`, `task.resumed`.
- **Tool (4):** `tool.execution_started`, `tool.execution_completed`, `tool.execution_failed`, `tool.approval_required`.
- **Multi-Agent (6):** `subagent.spawned`, `subagent.delegated`, `subagent.status_changed`, `subagent.completed`, `subagent.failed`, `subagent.result_aggregated`.
- **Approval (4):** `approval.requested`, `approval.approved`, `approval.rejected`, `approval.expired`.
- **Automation (6):** `job.scheduled`, `job.started`, `job.completed`, `job.failed`, `job.paused`, `job.resumed`.
- **World & Progression (9):** `world.entity_updated`, `world.player_updated`, `world.activity_started`, `world.activity_completed`, `world.resource_changed`, `world.quest_progress_changed`, `world.inventory_changed`, `world.discovery_unlocked`, `progression.updated`. *(Coalesced/throttled per `Section 10.3`; never one event per animation frame.)*
- **System (5):** `system.health_changed`, `system.provider_changed`, `system.notification_created`, `system.connection_warning`, `system.maintenance`.
*(Streaming adds 5 stream frames in Section 14.)*

---

## 14. Streaming Contract

Model output streaming (`A8`) uses dedicated WebSocket frames tied to `task_id` and `message_id`:
1. `stream.started` (`task_id`, `message_id`, `model_id`)
2. `stream.text_delta` (`message_id`, `delta`)
3. `stream.tool_call_started` / `stream.tool_call_delta` (`tool_name`, `call_id`)
4. `stream.completed` (`message_id`, `finish_reason`) — **Note:** `stream.completed` indicates only that one model turn's text stream finished; the overall `task` (`A1`) remains `RUNNING` until all tool loops/subagents finish and `task.completed` is emitted (`Part VI 6.6`).
5. `stream.error` / `stream.cancelled` (`code`, `message`).

---

## 15. Reconnection & Recovery

WebSocket is **not** a durable message queue (`Part VI 6.7`):
- **Client Backoff:** Reconnect with exponential backoff + jitter (`PROPOSED`).
- **Missed Event Recovery:** On reconnect, client resubscribes and calls `GET /api/v1/tasks/{id}/events?after_seq=<last_seq>` for active tasks and `GET /api/v1/world` + `GET /api/v1/world/bindings` for world snapshot reconciliation.
- **Duplicate Suppression:** Client deduplicates incoming WebSocket events using `id` / `sequence`.

---

## 16. Internal Event Bus Architecture

- **In-Process Rust Event Bus (`PROPOSED`):** Uses Tokio channels (`tokio::sync::broadcast` for multi-subscriber domain notifications + bounded `mpsc` for critical ordered consumers) inside the single Rust modular monolith. External brokers (`Kafka`, `RabbitMQ`, `NATS`, `Redis`) are explicitly excluded for MVP (`Part VII 7.1`).
- **Delivery Semantics:** At-least-once delivery for persisted `system_events` outbox events; best-effort/coalesced delivery for transient WebSocket UI notifications.
- **Synchronous Commands vs. Async Events:** Mutations (e.g., `task.cancel`, `approval.decide`) are synchronous Rust service calls returning `Result<T, Error>` after authorization and validation; events (`task.cancelled`, `approval.approved`) are emitted *after* the database commit.

---

## 17. Event Envelope

All internal Event Bus messages use the `Section 5.4` envelope (`PROPOSED` field additions noted):

```json
{
  "event_id": "evt_01J...",
  "event_type": "task.completed",
  "event_version": 1,
  "occurred_at": "2026-11-26T10:00:00.000Z",
  "producer": "agent-runtime",
  "correlation_id": "cor_01J...",
  "causation_id": "evt_01J_prev",
  "aggregate_id": "tsk_01J...",
  "payload": {
    "task_id": "tsk_01J...",
    "status": "COMPLETED"
  }
}
```

- **Mandatory Fields:** `event_id`, `event_type`, `event_version` (`schema_version`), `occurred_at` (`timestamp`), `producer`, `correlation_id`, `aggregate_id`, `payload`. `causation_id` is mandatory whenever triggered by a prior event/command.

---

## 18. Event Catalog

Namespaces: `system.*`, `agent.*`, `session.*`, `conversation.*`, `task.*`, `tool.*`, `memory.*`, `skill.*`, `subagent.*`, `workflow.*`, `scheduler.*`, `workspace.*`, `artifact.*`, `approval.*`, `security.*`, `provider.*`, `usage.*`, `world.*`, `progression.*`, `notification.*`.

| Event Name | v | Producer | Consumers | Persistence | Ordering & Idempotency | Security |
|---|---:|---|---|---|---|---|
| `system.started` | 1 | `core` | `scheduler`, `ws-hub` | Transient | Global startup | Internal |
| `agent.status_changed` | 1 | `agent-runtime` | `world-adapter`, `ws-hub` | `system_events` | Per `agent_id` | Internal |
| `session.created` | 1 | `session-svc` | `ws-hub` | Transient | Per `session_id` | Owner-scoped |
| `conversation.message_added` | 1 | `session-svc` | `ws-hub` | `messages` | Per `(session_id, seq_no)` | Redacted (`I4`) |
| `task.created` | 1 | `agent-runtime` | `world-adapter`, `hooks`, `ws-hub` | `system_events` + `task_events` | Per `task_id` | Owner-scoped |
| `task.started` | 1 | `agent-runtime` | `world-adapter`, `ws-hub` | `task_events` | Per `task_id` | Owner-scoped |
| `task.progress_updated` | 1 | `agent-runtime` | `world-adapter`, `ws-hub` | `task_events` | Per `(task_id, seq_no)` | Owner-scoped |
| `task.completed` | 1 | `agent-runtime` | `world-adapter`, `progression`, `hooks`, `notifications`, `ws-hub` | `system_events` + `task_events` | Idempotent by `event_id` | Owner-scoped |
| `task.failed` | 1 | `agent-runtime` | `world-adapter`, `hooks`, `notifications`, `ws-hub` | `system_events` + `task_events` | Idempotent by `event_id` | Redacted (`I4`) |
| `task.cancelled` | 1 | `agent-runtime` | `world-adapter`, `subagents`, `ws-hub` | `system_events` + `task_events` | Idempotent | Owner-scoped |
| `tool.execution_started` | 1 | `tool-svc` | `world-adapter`, `ws-hub` | `tool_executions` | Per `task_id` | Redacted (`I4`) |
| `tool.execution_completed` | 1 | `tool-svc` | `world-adapter`, `ws-hub` | `tool_executions` | Per `task_id` | Redacted (`I4`) |
| `memory.updated` | 1 | `memory-svc` | `ws-hub` | `memories` | Per `scope_id` | Scope-isolated |
| `skill.proposed` | 1 | `agent-runtime` | `approval-svc`, `notifications` | `skills` + `approvals` | Idempotent | Approval-gated |
| `subagent.spawned` | 1 | `orchestrator` | `world-adapter`, `ws-hub` | `system_events` + `subagent_runs` | Per `parent_task_id` | Isolated (`E3`) |
| `subagent.completed` | 1 | `orchestrator` | `world-adapter`, `ws-hub` | `system_events` + `subagent_runs` | Per `run_id` | Isolated (`E3`) |
| `workflow.started` | 1 | `workflow-eng` | `world-adapter`, `ws-hub` | `system_events` + `workflow_runs` | Per `workflow_run_id` | Owner-scoped |
| `scheduler.job_triggered` | 1 | `scheduler` | `agent-runtime`, `world-adapter`, `ws-hub` | `scheduled_jobs` + `tasks` | Atomic DB trigger | Owner-scoped |
| `workspace.checkpoint_created` | 1 | `workspace-svc` | `ws-hub` | `checkpoints` | Per `workspace_id` | `I6` isolated |
| `artifact.created` | 1 | `artifact-svc` | `world-adapter`, `ws-hub` | `system_events` + `artifacts` | Idempotent by `artifact_id` | Owner-scoped |
| `approval.requested` | 1 | `security-svc` | `notifications`, `ws-hub`, `channels` | `system_events` + `approvals` | Per `approval_id` | Redacted (`I4`) |
| `approval.decided` | 1 | `security-svc` | `agent-runtime`, `ws-hub` | `approvals` + `audit_logs` | Single-use decision | Audited (`I7`) |
| `security.policy_denied` | 1 | `security-svc` | `notifications`, `ws-hub` | `audit_logs` | Append-only | Security-critical |
| `provider.health_changed` | 1 | `provider-router` | `ws-hub` | Transient | Per `provider_id` | No secrets |
| `usage.recorded` | 1 | `observability` | `compute-budget`, `world-adapter`, `ws-hub` | `usage_records` | Idempotent | No secrets |
| `world.state_synced` | 1 | `world-engine` | `ws-hub` | Transient / `world_state` | Coalesced | World-only |
| `progression.reward_granted` | 1 | `progression-svc` | `ws-hub`, `world-engine` | `player_progression` | Idempotent by `event_id` | Non-gating |
| `notification.created` | 1 | `notify-svc` | `ws-hub`, `channels` | `notifications` | Per `notification_id` | Redacted (`I4`) |

---

## 19. Command vs. Event Rules

- **Commands** (`task.cancel`, `approval.decide`, `job.trigger`, `world.action`) express *intent*, undergo `I8`/`I9` authorization and validation synchronously, and may fail (`403`, `409`, `422`).
- **Events** (`task.cancelled`, `approval.decided`, `scheduler.job_triggered`) record immutable *facts* that already committed. Consumers must never treat an event as a substitute for authorization.

---

## 20. Event Reliability & Persistence

- **Transactional Outbox (`system_events`, `PROPOSED`):** When a database state change must reliably notify downstream consumers (`world-adapter`, `progression`, `event_hooks`), the service inserts the `system_events` row (`delivery_status = 'pending'`) inside the **same SQLite transaction** as the domain mutation (`tasks`, `artifacts`, `subagent_runs`).
- **Outbox Dispatcher:** A Tokio background worker polls/wakes on pending `system_events`, dispatches to in-process consumers, retries failed deliveries with bounded backoff, and marks `delivery_status = 'processed'`.
- **Idempotency & Cleanup:** Consumers check `event_id` (e.g., `quests.reward_claimed_event_id`, `world_agent_bindings.last_event_id`). Processed `system_events` older than the retention window (`OPEN DECISION`, `PROPOSED`: 7–30 days) are pruned periodically.

---

## 21. Agent-World Integration Contract

The **World Event Adapter** subscribes to internal Agent/Workflow/Artifact/Usage events and updates `world_agent_bindings` (`Section 2.4`, `Part VIII`):

| Authoritative Agent Event | World Representation Update | Traceability & Idempotency |
|---|---|---|
| `task.created` | Create `agent_linked` Quest (`W21`) / `world_agent_bindings` (`worker` or `dungeon`) | Linked by `task_id` & `event_id` |
| `task.started` | Transition linked Quest to `active` / Worker to `working` | Sequence/timestamp check prevents stale overwrite |
| `task.completed` | Update Quest progress / Worker `completed` state | Idempotent by `event_id` |
| `task.failed` | Display failure state on Quest / Worker (`K3` summary) | Never mutates `tasks` |
| `subagent.spawned` | Spawn `W13` Subagent entity linked to `subagent_run_id` | Capped visual entities (`Section 10.3`) |
| `tool.execution_started` / `completed` | Update `W38` Worker activity animation | Coalesced for WS (`H4`) |
| `artifact.created` | Create `W40` Artifact reference at `W41` Workspace | Points to `artifact_id` (`G5`) |
| `workflow.started` | Activate `W37` World Automation station | Read-only projection |
| `usage.recorded` | Update `W42` Compute Budget visualization (`compute_budgets`) | Strictly separate from `W32` Mana |

**Mandatory Isolation Guarantees:**
1. World Simulation cannot write to `tasks`, `subagent_runs`, or `artifacts`.
2. World animation or rendering failure never alters backend task outcomes.
3. Out-of-order events are ignored if older than `world_agent_bindings.last_event_id` / sequence.
4. Missed events are recovered via `GET /api/v1/world/bindings` + `GET /api/v1/tasks`.
5. Player XP (`W29`) is never derived from token usage (`K5`); Mana (`W32`) is never coupled to Compute Budget (`W42`).

---

## 22. External Provider Contracts

- **Unified Adapter Trait (`L2`):** Internal runtime calls `ProviderAdapter::chat_completion(NormalizedRequest)` / `stream_completion(...)` without knowing vendor wire formats (OpenAI, Anthropic, Ollama, custom).
- **Capability Declaration:** Each model (`models`) declares `supports_streaming`, `supports_tools`, `supports_vision`, `supports_audio`. `A6` never routes a capability request to an incapable model.
- **Credentials & Errors:** `L2` resolves `secret_ref_id` via `I4` in memory at call time, enforces `Reqwest` timeouts, classifies `429`/`5xx`/timeouts for `F8` Retry & `A7` Fallback, and normalizes token usage into `usage_records` (`K5`).

---

## 23. MCP Integration Contract

- **Server Identity & Discovery (`D7`):** Connects via `stdio`, `http`, or `sse`, discovers tools into `tools` (`source_type = 'mcp'`, namespaced `mcp:<server>:<tool>` `PROPOSED`), and validates JSON Schemas (`M7`).
- **Trust & Execution:** New MCP servers default to `trust_approved = 0, enabled = 0` (`Section 6.3`). Every invocation passes `D9`/`I2`/`I3` and wraps returned content in `I10` untrusted-data boundaries.

---

## 24. External Channel Contracts

- **Ingress & Allowlisting (`H5`–`H7`):** Telegram, Discord, and WhatsApp adapters verify sender/chat IDs against `channel_connections.allowlist_json` before routing to `H9` (`sessions`).
- **Security Parity:** External channels cannot bypass `I1`–`I3` agent permissions or `I3` approval gates; `High`-risk approvals must still be explicitly confirmed.
- **Delivery & Errors:** Channel API failures/rate limits retry with bounded backoff (`F8`) without failing backend `tasks`.

---

## 25. Webhook Contract

- **Ingress (`POST /webhooks/{route_token}`, `F5`):**
  - Verifies HMAC-SHA256 signature (`X-Craftoria-Signature`, `PROPOSED`) or bearer secret via `I4` `secret_references`.
  - Enforces replay protection (timestamp window + `X-Delivery-Id` idempotency cache, `PROPOSED`) and per-route rate limits.
  - Wraps incoming payload as untrusted (`I10`) before passing to target task/workflow; logs failures to `audit_logs` (`I7`).

---

## 26. Authentication & Authorization Requirements

- **REST & WebSocket:** Protected routes require `I8` authentication (session cookie or Bearer token) and `I9` scope/permission checks. Local mode localhost bypass vs. mandatory auth is `OPEN DECISION` (`Section 12.1`); Self-Hosted Cloud VPS mode **requires** authentication (`Section 12.1`).
- **Device & Session Expiry:** Expired `auth_sessions` return `401` (REST) or close WS (`4401`); revoking a device (`H10`) immediately invalidates its sessions and closes active WebSockets.
- **Agent & Workspace Boundaries:** Agents operate strictly under `permission_profiles` (`I1`) and `workspaces` (`I6`); API UUIDs never imply authorization.

---

## 27. Versioning & Compatibility

- **REST:** Path-versioned (`/api/v1`). Additive JSON fields are backward-compatible; unknown fields in responses should be ignored by clients.
- **WebSocket & Events:** Envelope carries `protocol_version: 1` / `event_version: 1`. Consumers must ignore unknown `event_type`s and unknown payload fields gracefully.
- **Frontend/Backend Skew:** Frontend checks `/api/v1/system/status` version/capabilities on load and warns if incompatible.

---

## 28. Observability

- **End-to-End Traceability (`K1`):** A single `correlation_id` propagates across:  
  `Frontend (X-Correlation-Id)` -> `Axum Gateway (H3)` -> `Agent Runtime (A1)` -> `Tool Execution (D11)` -> `Event Bus / Outbox (system_events)` -> `World Event Adapter (W38)` -> `WebSocket (H4)` -> `Frontend`.
- **Metrics & Redaction:** Tracks request latency, HTTP error rates, WS active connections, outbox queue depth/retries, and provider errors (`K3`, `K4`), with `I4` secret redaction applied to all logs and diagnostic payloads.

---

## 29. Testing & Contract Validation

- **REST Contract Tests:** Validate valid/invalid payloads, `401`/`403` authz enforcement, `404`/`409`/`422` error envelopes, cursor pagination, and `Idempotency-Key` deduplication.
- **WebSocket Contract Tests:** Validate authenticated upgrade, unauthorized topic rejection, token streaming (`stream.started` -> `stream.text_delta` -> `stream.completed` vs. `task.completed`), reconnect recovery, and device revocation disconnect.
- **Event Bus & Outbox Tests:** Validate transactional outbox commit consistency, consumer retry/idempotency, ordering, and restart recovery.
- **Agent-World Integration Tests:** Validate task/subagent/artifact/budget mapping, duplicate/out-of-order event handling, and zero impact on backend tasks when World Simulation fails.
- **Machine-Readable Contract Formats (`PROPOSED`):**
  - **OpenAPI 3.1** (generated from Axum/Serde types, e.g., `utoipa`) for `/api/v1/*` REST validation and TypeScript client generation.
  - **JSON Schema** for WebSocket/Event Bus payloads (`tools.schema_json`, `system_events`).
  - **AsyncAPI 3.0** (`PROPOSED`) for documenting `/api/v1/ws` channels and Event Bus envelopes.
  *(No standalone OpenAPI/AsyncAPI/JSON Schema files are generated during this documentation assignment.)*

---

## 30. Cross-Document Consistency Audit

1. **Database Schema Alignment:** All REST endpoints, WebSocket projections, and Outbox events align 1:1 with the 49 tables in [CRAFTORIA-DATABASE-SCHEMA.md](./CRAFTORIA-DATABASE-SCHEMA.md) (including `system_events`, `world_agent_bindings`, `compute_budgets`, `usage_records`, `approvals`, `checkpoints`).
2. **Feature Spec Alignment:** Supports all 333 functional requirements and 185 acceptance criteria in [CRAFTORIA-FEATURE-SPECIFICATIONS.md](file:///C:/Users/DreenkaDev/Documents/craftoria/CRAFTORIA-FEATURE-SPECIFICATIONS.md), including offline UI startup without AI providers (`GET /health` + `GET /api/v1/sessions/{id}/messages` + `GET /api/v1/world`).
3. **Architecture Alignment:** Preserves the Rust modular monolith (`Axum`, `Tokio`, `SQLx`/`SQLite`), Svelte 5 + PixiJS frontend, single-user/private scope, and Local/Docker Compose deployment.
4. **Reconciled Conflict (OpenAI `/v1/*` vs. `/api/v1/*`):** `/api/v1/*` is used for native Craftoria APIs while `/v1/chat/completions` and `/v1/models` are preserved at `/v1/*` solely for `L3` OpenAI-compatible external tool compatibility.

---

## 31. Open Decisions & Proposed Recommendations

| Item | Classification | Notes |
|---|---|---|
| Base REST path `/api/v1` and WS path `/api/v1/ws` | `PROPOSED` | Standard versioned prefix (`Part IV 4.1`). |
| Unified `{"data", "meta"}` & `{"error"}` envelopes | `PROPOSED` | Consistent parsing across Svelte 5 and CLI. |
| Cursor pagination (`?cursor=&limit=`) | `PROPOSED` | Avoids offset drift on live logs/messages. |
| In-process Tokio Event Bus + `system_events` Outbox | `PROPOSED` | Reliable delivery without external brokers. |
| `Idempotency-Key` header & `system_events` retention | `OPEN DECISION` | Exact TTL/cleanup window requires confirmation. |
| Rate-limiting thresholds per route/IP/webhook | `OPEN DECISION` | Target RPS/burst budgets require confirmation (`Section 6.2`). |
| Local-mode auth requirement (localhost bypass vs. login) | `OPEN DECISION` | Cloud VPS mode requires `I8` auth (`Section 12.1`). |
| WhatsApp transport & Browser automation engine | `OPEN DECISION` | Inherited from `H7` and `D6` specs. |
| OpenAPI + AsyncAPI + JSON Schema CI validation | `PROPOSED` | Recommended machine-readable contract tooling. |

---

## 32. Final Completeness Checklist & 153-Feature Traceability Matrix

### 32.1 Audit Summary

- **REST Endpoints Documented:** **105** endpoints across Groups A–U (all in 12-field specification format).
- **WebSocket Message Types Documented:** **49** (`6` Client-to-Server + `38` Server-to-Client domain events + `5` Streaming frames).
- **Internal Event Bus Types Documented:** **28** cataloged core events across 20 namespaces.
- **External Integration Contracts:** **4** (`AI Providers`, `MCP`, `External Channels`, `Webhooks`).
- **Features Covered:** **153 / 153** (`111` Agent + `42` World).

### 32.2 Complete 153-Feature API & Event Traceability Matrix

| Feature ID | Contract Surface (REST / WebSocket / Internal Event / Not Applicable) |
|---|---|
| `A1` | `POST /api/v1/tasks`, `POST /api/v1/sessions/{id}/messages` \| WS `task.*` \| Event `task.*` |
| `A2` | `GET /api/v1/tasks/{id}` (`plan`), `GET /api/v1/tasks/{id}/events` \| WS `task.progress_updated` \| Event `task.progress_updated` |
| `A3` | `GET /api/v1/tool-executions` \| WS `tool.execution_*` \| Event `tool.execution_*` |
| `A4`, `A5` | `GET /api/v1/sessions/{id}` (`compaction_summary`) \| Internal runtime context assembly (no direct public endpoint needed) |
| `A6`, `A7` | `GET/POST/PATCH /api/v1/providers`, `GET /api/v1/models` \| WS `system.provider_changed` \| Event `provider.health_changed` |
| `A8` | WS `stream.started`, `stream.text_delta`, `stream.tool_call_*`, `stream.completed`, `stream.error` \| `POST /v1/chat/completions` (SSE) |
| `A9` | `GET/POST /api/v1/sessions`, `GET/PATCH /api/v1/sessions/{id}` \| Event `session.created` |
| `A10` | `GET/POST /api/v1/sessions/{id}/messages` \| Event `conversation.message_added` |
| `B1`–`B6` | `GET/POST /api/v1/memories`, `PATCH/DELETE /api/v1/memories/{id}` \| Event `memory.updated` (`B4` session scope isolated internally) |
| `C1`–`C6` | `GET/POST /api/v1/skills`, `PATCH/DELETE /api/v1/skills/{id}`, `POST /api/v1/skills/{id}/validate` \| Event `skill.proposed` (`C2`/`C3` internal context loading) |
| `D1`, `D8`, `D10` | `GET/POST /api/v1/tools`, `PATCH /api/v1/tools/{id}` |
| `D2`–`D4` | `GET /api/v1/workspaces/{id}/files*`, `GET /api/v1/tool-executions` \| WS `tool.execution_*` \| Internal OS/sandbox tool handlers |
| `D5`, `D6` | `GET /api/v1/tool-executions`, `GET /api/v1/artifacts` \| Internal outbound HTTP/browser tool handlers |
| `D7` | `GET/POST/PATCH /api/v1/mcp-servers`, `GET /api/v1/tools` \| External MCP contract (`Section 23`) |
| `D9` | `GET/POST /api/v1/permission-profiles`, `GET /api/v1/audit-logs` \| Event `security.policy_denied` |
| `D11` | `GET /api/v1/tool-executions` \| Event `tool.execution_completed` |
| `E1`, `E6`, `E8`, `E9` | `GET /api/v1/tasks/{id}/subagents`, `POST /api/v1/tasks/{id}/delegate` \| WS `subagent.*` \| Event `subagent.*` |
| `E2`, `E3`, `E4`, `E5`, `E7` | `GET/POST/PATCH/DELETE /api/v1/agents` \| WS `agent.*`, `task.*` \| Event `agent.status_changed` (`E2`/`E3` internal Tokio isolation) |
| `F1`, `F2`, `F7`, `F9` | `GET/POST /api/v1/jobs`, `PATCH/DELETE /api/v1/jobs/{id}`, `POST /api/v1/jobs/{id}/trigger`, `POST /api/v1/tasks/{id}/pause\|resume` \| WS `job.*` \| Event `scheduler.job_triggered` |
| `F3`, `F6`, `F8` | `POST /api/v1/tasks`, `POST /api/v1/tasks/{id}/retry` \| WS `task.*` \| Internal Tokio background workers & retry |
| `F4` | `GET/POST /api/v1/hooks` \| Event Bus internal hook dispatcher |
| `F5` | `GET/POST /api/v1/webhooks`, `POST /webhooks/{route_token}` \| External Webhook contract (`Section 25`) |
| `G1`–`G4`, `G6` | `GET/POST /api/v1/workspaces`, `GET /api/v1/workspaces/{id}/files*`, `PUT /api/v1/workspaces/{id}/files/content` |
| `G5` | `GET /api/v1/artifacts`, `GET /api/v1/artifacts/{id}`, `GET /api/v1/artifacts/{id}/download`, `DELETE /api/v1/artifacts/{id}` \| Event `artifact.created` |
| `G7`, `G8` | `GET /api/v1/workspaces/{id}/checkpoints`, `POST /api/v1/checkpoints/{id}/rollback` \| Event `workspace.checkpoint_created` |
| `H1`, `H2` | Svelte 5 Web UI consuming `/api/v1/*` REST + `/api/v1/ws` WebSocket (`POST /api/v1/sessions/{id}/messages`) |
| `H3`, `H4` | Axum Gateway (`/api/v1/*`, `/api/v1/ws`) |
| `H5`–`H7`, `H9` | `GET/POST /api/v1/channels` \| External Channel contracts (`Section 24`) |
| `H8` | `GET /api/v1/notifications`, `POST /api/v1/notifications/{id}/read` \| WS `system.notification_created` \| Event `notification.created` |
| `H10` | `GET /api/v1/devices`, `POST /api/v1/devices/{id}/revoke`, `POST /api/v1/auth/login` |
| `I1`, `I2` | `GET/POST /api/v1/permission-profiles` \| Enforced at `H3` & `A3` |
| `I3` | `GET /api/v1/approvals`, `POST /api/v1/approvals/{id}/decide` \| WS `approval.*` \| Event `approval.*` |
| `I4` | Secret redaction across all REST/WS responses (`providers`, `webhooks`, `channels` accept secrets on write, never return plaintext) |
| `I5`, `I6`, `I10` | Enforced internally at `D2`–`D8`, `F5`, `L1`, `workspaces/{id}/files*` \| Event `security.policy_denied` |
| `I7` | `GET /api/v1/audit-logs` \| Internal append-only `audit_logs` |
| `I8`, `I9` | `POST /api/v1/auth/login`, `POST /api/v1/auth/logout` \| Enforced on all `/api/v1/*`, `/v1/*`, `/api/v1/ws` |
| `J1`–`J7` | `POST /api/v1/sessions/{id}/messages` (attachments), `GET /api/v1/models` (capabilities), `GET /api/v1/artifacts/{id}/download` \| `L2` Provider Adapters |
| `K1`–`K4`, `K8`, `K9` | `GET /health`, `GET /api/v1/system/status`, `GET /api/v1/metrics`, `GET /api/v1/tool-executions`, `GET /api/v1/tasks/{id}/events` \| WS `system.health_changed` |
| `K5` | `GET /api/v1/usage` \| Event `usage.recorded` |
| `K6`, `K7` | `GET /api/v1/tasks`, `GET /api/v1/tasks/{id}`, `POST /api/v1/tasks/{id}/retry` \| Internal startup recovery |
| `L1`, `L7` | Internal plugin lifecycle & Rust/SDK interface (`tools` / `plugins` tables; `OPEN DECISION` on plugin management REST endpoints) |
| `L2` | `GET/POST/PATCH /api/v1/providers` \| Internal `ProviderAdapter` trait (`Section 22`) |
| `L3` | `POST /v1/chat/completions`, `GET /v1/models` |
| `L4` | CLI (`Clap`) calling `/api/v1/*` or local DB commands (`M9`) |
| `L5` | `GET /api/v1/system/config` |
| `L6`, `M8` | Portable config/data export handled via CLI/REST over existing entities (`agents`, `skills`, `workflows`, `usage`, `messages`) |
| `M1` | `GET/POST /api/v1/skills`, `POST /api/v1/approvals/{id}/decide` \| Event `skill.proposed` |
| `M2` | `POST /api/v1/tasks` (`goal_id`) \| Internal `goals` service (`OPEN DECISION`: dedicated `/api/v1/goals` CRUD) |
| `M3`, `M4` | `POST /api/v1/sessions/{id}/steer`, `POST /api/v1/tasks/{id}/cancel` \| WS `command` (`session.steer`, `task.cancel`) |
| `M5` | `GET/POST /api/v1/batches` |
| `M6` | `GET/POST /api/v1/workflows`, `POST /api/v1/workflows/{id}/execute` \| Event `workflow.started` |
| `M7` | `GET /api/v1/tools` (`schema`) |
| `M9` | `GET/POST /api/v1/backups`, `POST /api/v1/backups/{id}/restore` |
| `W1`–`W12`, `W14`, `W17`–`W20`, `W22`–`W28`, `W31`, `W32`, `W36` | `GET /api/v1/world`, `GET /api/v1/world/chunks`, `POST /api/v1/world/actions`, `GET /api/v1/world/inventory`, `POST /api/v1/world/craft`, `GET/POST/DELETE /api/v1/world/pins` \| WS `world.*` |
| `W13`, `W37`–`W41` | `GET /api/v1/world/bindings` \| WS `world.entity_updated`, `world.activity_*` \| Event Bus -> World Event Adapter (`Section 21`) |
| `W15`, `W16`, `W33`–`W35` | **Not Applicable as Public API:** Client/World simulation internals (`W15` pathfinding, `W16` hitboxes, `W33`–`W35` static PixiJS sprites/tilesets) |
| `W21`, `W29`, `W30` | `GET /api/v1/progression`, `GET /api/v1/quests`, `POST /api/v1/quests/{id}/claim` \| WS `progression.updated`, `world.quest_progress_changed` \| Event `progression.reward_granted` |
| `W42` | `GET /api/v1/compute-budgets`, `GET /api/v1/usage` \| Event `usage.recorded` |
