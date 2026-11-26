# CRAFTORIA — TECHNICAL ARCHITECTURE & SYSTEM DESIGN

## 1. Document Overview

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria Technical Architecture & System Design |
| **Version / Status** | v1.0 — Primary Technical Blueprint |
| **Date** | 26 November 2026 |
| **Architectural Style** | Rust Modular Monolith + Svelte 5 / TypeScript / PixiJS Frontend |
| **Source Documents** | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md), [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md), [CRAFTORIA-FEATURE-SPECIFICATIONS.md](./CRAFTORIA-FEATURE-SPECIFICATIONS.md), [CRAFTORIA-DATABASE-SCHEMA.md](./CRAFTORIA-DATABASE-SCHEMA.md), [CRAFTORIA-API-CONTRACT.md](./CRAFTORIA-API-CONTRACT.md), [CRAFTORIA-SECURITY-ARCHITECTURE.md](./CRAFTORIA-SECURITY-ARCHITECTURE.md), [CRAFTORIA-UI-UX-SPECIFICATION.md](./CRAFTORIA-UI-UX-SPECIFICATION.md), [CRAFTORIA-WORLD-GAME-DESIGN.md](./CRAFTORIA-WORLD-GAME-DESIGN.md) |
| **Postponed / Unavailable** | `CRAFTORIA-ASSET-PRODUCTION-SPECIFICATION.md` (intentionally postponed; does not block core architecture). |

All eight available source documents were reviewed in full. Detailed agent loop internals are deferred to `CRAFTORIA-AGENT-RUNTIME-DESIGN.md`, and detailed test cases to `CRAFTORIA-TESTING-STRATEGY.md`.

---

## 2. Product and Architecture Principles

1. **Agent Execution First:** Agent execution and automation are the primary product; World View is a presentation and interaction layer.
2. **Domain & Authority Separation:** World Simulation is strictly separate from Agent Runtime. Backend Rust services + SQLite own all authoritative task, approval, and permission state.
3. **Independent Dashboard:** Control Dashboard (`/dashboard`) is directly accessible without initializing PixiJS; closing World View never pauses or cancels running tasks.
4. **No Progression Gating:** Player XP (`W29`), Level (`W30`), Quests (`W21`), and Mana (`W32`) never gate agent capabilities or `W42`/`K5` compute budgets.
5. **Local & Cloud Parity:** Local desktop/CLI and self-hosted Docker Compose VPS deployments run the exact same modular-monolith binary, schema, API, and security policies.
6. **Provider-Agnostic & Offline-Capable:** Supports cloud (OpenAI, Anthropic, OpenAI-compatible) and local (Ollama) providers, while remaining navigable offline for persisted history, artifacts, and world gameplay.
7. **Backend-Enforced Security:** All `I8` AuthN, `I9` AuthZ, `I1`–`I3` permissions/approvals, `I4` secret isolation, and `I6` workspace checks are enforced in Rust.
8. **No Premature Microservices:** Single modular-monolith binary; no Kubernetes or distributed message brokers in MVP.

---

## 3. Technology Stack

### 3.1 Baseline Stack

- **Backend:** Rust, `tokio` (async runtime), `axum` (HTTP REST + WebSocket `H3`/`H4`), `reqwest` (outbound HTTP/providers/SSRF guard), `serde` / `serde_json` (serialization), `sqlx` (compile-time/async SQLite access + migrations), `sqlite` (WAL mode), `tracing` / `tracing-subscriber` (structured logs & spans), `clap` (CLI `L4`), `figment` + `toml` (layered config `L5`).
- **Frontend:** Svelte 5, TypeScript, PixiJS (lazy-loaded 2D renderer), native `fetch` + `WebSocket`.
- **Infrastructure:** Docker, Docker Compose, persistent host volumes, forward SQLx migrations, SQLite WAL-safe online backup (`VACUUM INTO`).

### 3.2 Recommended Additional Dependencies (Security & Operations)

| Crate / Package | Problem Solved | Why Baseline Insufficient | Overhead & License | Status |
|---|---|---|---|---|
| **`argon2`** | `users.password_hash` KDF (`I8`) | `serde`/`sqlx` lack memory-hard password hashing | Low runtime (on login only); MIT/Apache-2.0 | **Essential** |
| **`sha2` + `hmac`** | `token_hash`, `checksum_sha256`, `F5` webhook HMAC-SHA256 | Standard crypto primitives not in stdlib | Negligible; MIT/Apache-2.0 | **Essential** |
| **`keyring`** *(optional/feature-gated)* | OS Credential Store (`I4` Local mode on Windows/Linux) | Plaintext files/DB unacceptable for secrets | Negligible; MIT/Apache-2.0 | **Essential (Local)** |
| **`cron`** *(or `croner`)* | `F1` cron expression parsing & next-run calculation | Tokio timers lack calendar/timezone cron syntax | Negligible; MIT/Apache-2.0 | **Essential** |
| **`governor`** *(or tower-governor)* | `H3`/`F5`/`I8` rate limiting (`429`) | Axum core has no built-in token-bucket limiter | Low in-memory; MIT/Apache-2.0 | **Essential** |
| **`dompurify`** *(Frontend)* | `H2` XSS sanitization for LLM markdown/HTML | Svelte `{@html}` is unsafe for untrusted `I10` output | ~20 KiB gzipped; Apache-2.0/MPL-2.0 | **Essential** |

---

## 4. Architectural Style

Craftoria uses a **Modular Monolith** (`crates/craftoria/src/`):
- **Why Modular Monolith:** Single-user/private deployment runs comfortably in one Rust process (`< 100 MiB` base RAM), eliminates network serialization/RPC overhead between domains, shares one SQLite WAL file for atomic transactions (`PRAGMA foreign_keys = ON`), and simplifies local + Docker Compose installation.
- **Extraction Criteria (Future):** A module may be extracted into a separate process/service only when proven necessary by: (1) untrusted sandboxing (`I5` dedicated execution worker container), (2) heavy local browser automation (`D6` headless Chromium sidecar), or (3) multi-node horizontal scaling (explicitly post-MVP).

---

## 5. System Context

```mermaid
flowchart TB
    USER["User (Browser / CLI / Channels)"]
    subgraph FE_SYS["Frontend (Browser)"]
        SVELTE["Svelte 5 App (Dashboard, Chat, Quick Control)"]
        PIXI["PixiJS World Renderer (Lazy Loaded)"]
    end
    subgraph BE_SYS["Craftoria Rust Modular Monolith"]
        GW["Axum API & WS Gateway"]
        CORE["Agent Runtime, Orchestrator, Security, Automation, World, Progression"]
        DB["SQLite WAL Database"]
        FS["Local / Volume Workspaces & Artifacts"]
    end
    subgraph EXT["External Systems"]
        CLOUD_AI["Cloud AI Providers (OpenAI, Anthropic, Compatible)"]
        LOCAL_AI["Local AI Providers (Ollama)"]
        MCP["MCP Servers (Stdio / HTTP / SSE)"]
        CHAN["External Channels (Telegram, Discord, WhatsApp) & Webhooks"]
    end

    USER --> SVELTE
    USER --> PIXI
    USER --> CHAN
    SVELTE -->|HTTP / WS| GW
    PIXI -->|World Actions & WS| GW
    CHAN -->|Inbound / Outbound| GW
    GW --> CORE
    CORE --> DB
    CORE --> FS
    CORE -->|Reqwest + I4| CLOUD_AI
    CORE -->|Reqwest| LOCAL_AI
    CORE -->|Stripped Env / I10| MCP
```

---

## 6. High-Level Architecture

```mermaid
flowchart TB
    subgraph Client["Presentation (Svelte 5 + TypeScript)"]
        DASH["Control Dashboard (/dashboard)"]
        QCP["Quick Control Popup"]
        WVIEW["World View (PixiJS Lazy)"]
    end

    GW["Axum Gateway (AuthN I8, AuthZ I9, Rate Limit, WS Hub H4)"]

    subgraph Domains["Internal Rust Domains (crates/craftoria/src/)"]
        AGENT["Agent & Multi-Agent (A, E)"]
        PROV["Provider Router (L2, A6)"]
        TOOLS["Tools & Skills & Memory (B, C, D)"]
        AUTO["Automation & Scheduler (F, M5, M6)"]
        SEC["Security Engine (I1-I10)"]
        WS_DOM["Workspace & Artifacts (G)"]
        WORLD["World & Progression (W1-W42)"]
    end

    BUS["Internal Event Bus (tokio::sync::broadcast + mpsc)"]
    INFRA["Shared Infrastructure (SQLx Pool, Serialized Writer, Secret Mgr, Config)"]

    DASH & QCP & WVIEW -->|HTTP / WS| GW
    GW --> AGENT & SEC & WS_DOM & WORLD & AUTO
    AGENT --> PROV & TOOLS & SEC & BUS
    TOOLS --> WS_DOM & SEC
    AUTO --> AGENT & BUS
    BUS -->|One-Way Projection| WORLD
    Domains --> INFRA
```

- **Frontend Responsibilities:** Presentation, local UI state, lazy PixiJS rendering, input capture, XSS sanitization (`H2`).
- **Backend Responsibilities:** Authoritative state, LLM orchestration, tool execution, security enforcement, scheduling, persistence.
- **Infrastructure Responsibilities:** SQLite WAL pool/writer, `tracing`, `figment` config, `I4` secret store, `M9` backups.

---

## 7. Domain and Module Architecture

Every domain in `crates/craftoria/src/` obeys strict ownership and acyclic dependency rules:

| Domain / Module | Responsibilities | Public Interface | Dependencies | Data Owned (SQLite) | Events Produced / Consumed | Forbidden Dependencies |
|---|---|---|---|---|---|---|
| **7.1 Core Infrastructure** (`core/`, `storage/`, `events/`, `observability/`) | Lifecycle, Figment config (`L5`), SQLx pool + writer queue, Event Bus, `tracing` (`K1`–`K3`), `/health` (`K8`). | `AppState`, `EventBus`, `DbPool`, `Config` | None (leaf foundation) | `app_settings`, `migrations`, `system_events` | Publishes `system.*` | **Cannot** depend on any domain module |
| **7.2 API Gateway** (`api/`) | Axum REST/WS/OpenAI-compat/Webhook routing, `I8`/`I9` middleware, rate limiting, validation, `H4` WS hub. | `Router`, `WsHub` | Core, Security, all Domain Services | `notifications` (read/ack) | Bridges EventBus → WS clients | **No** business logic in handlers |
| **7.3 Agent Domain** (`agent/`) | Agent lifecycle (`E5`), Runtime loop (`A1`–`A5`, `A8`–`A10`), Sessions, Tasks (`K7`), Steering (`M3`, `M4`). | `AgentService`, `TaskService`, `SessionService` | Core, Security, Provider, Tools, Skills, Memory, Workspace | `agents`, `sessions`, `messages`, `tasks`, `task_events`, `goals` | **Produces:** `agent.*`, `task.*`, `stream.*` | **Cannot** depend on World, Progression, or PixiJS |
| **7.4 Multi-Agent Domain** (`agent/orchestrator.rs`) | Main Agent orchestration, `subagent_runs` (`E1`, `E9`), roles (`E4`), parallel execution (`E2`), aggregation (`E8`). | `OrchestratorService` | Agent, Security (`E1 <= parent`), Core | `agent_roles`, `subagent_runs` | **Produces:** `subagent.*` | **Cannot** bypass `I1`–`I3` or World |
| **7.5 Provider Domain** (`providers/`) | OpenAI, Anthropic, Ollama, Custom adapters (`L2`), model registry, routing (`A6`), fallback (`A7`), usage (`K5`). | `ProviderRouter` trait/svc | Core, Security (`I4`), `reqwest` | `providers`, `models`, `usage_records`, `compute_budgets` | **Produces:** `system.provider_changed` | **Cannot** store raw keys in DB |
| **7.6 Tool & Integration Domain** (`tools/`) | Tool registry (`D1`), FS (`D2`), Terminal (`D3`), Process (`D4`), Web (`D5`), Browser (`D6`), MCP (`D7`), Custom (`D8`), `D11`. | `ToolExecutor`, `ToolRegistry` | Core, Security (`D9`, `I3`, `I5`, `I10`), Workspace (`I6`) | `tools`, `mcp_servers`, `plugins`, `tool_executions` | **Produces:** `tool.*` | **Cannot** bypass `D9`/`I3`/`I6` |
| **7.7 Skills Domain** (`skills/`) | `SKILL.md` parser (`C1`), discovery (`C4`), install/manage (`C5`), validation (`C6`), self-learning (`M1`). | `SkillService` | Core, Security (`I3`), Tools (`D1` check) | `skills` | **Produces:** `skill.proposed` (via `I3`) | **Cannot** auto-enable unvalidated skills |
| **7.8 Memory Domain** (`memory/`) | Persistent/User/Project/Session memory (`B1`–`B6`), FTS5 search (`memories_fts`), isolation. | `MemoryService` | Core, Security (`I4` redaction) | `memories`, `memories_fts` | None | **Cannot** leak across `(scope_type, scope_id)` |
| **7.9 Automation Domain** (`automation/`) | Scheduler (`F1`–`F3`, `F7`), Event Hooks (`F4`), Webhooks (`F5`), Heartbeat (`F6`), Workflows (`M6`), Batches (`M5`), Channels (`H5`–`H7`). | `SchedulerService`, `WorkflowService` | Core, Agent, Security (`I3`, `I4`, `I8`), EventBus | `scheduled_jobs`, `event_hooks`, `webhooks`, `workflows`, `workflow_runs`, `batches`, `channel_connections` | **Produces:** `job.*`<br>**Consumes:** `EventBus` (for `F4`) | **Cannot** use in-memory-only cron state |
| **7.10 Workspace Domain** (`workspace/`) | Workspace roots (`G1`), File ops (`G2`), Patches (`G3`), Git (`G4`), Artifacts (`G5`), Checkpoints (`G7`), Rollback (`G8`). | `WorkspaceService` | Core, Security (`I6`, `I3`, `I7`) | `workspaces`, `artifacts`, `checkpoints` | **Produces:** `artifact.*` (via `task.*`) | **Cannot** access paths outside `I6` root |
| **7.11 Security Domain** (`security/`) | AuthN (`I8`), AuthZ (`I9`), Profiles (`I1`, `I2`), Approvals (`I3`), Secrets (`I4`), Sandbox (`I5`), Path Guard (`I6`), Audit (`I7`), `I10`. | `SecurityEngine`, `ApprovalService`, `SecretManager` | Core | `users`, `devices`, `auth_sessions`, `secret_references`, `permission_profiles`, `approvals`, `audit_logs` | **Produces:** `approval.*`, `security.policy_denied` | **Cannot** trust frontend or LLM output |
| **7.12 World Domain** (`world/`) | `world_state`, `world_seed`, `world_locations`, `world_chunk_deltas`, `world_entities`, `player_state`, `inventory_items`, `custom_map_pins`, `world_agent_bindings`. | `WorldService`, `WorldEventAdapter` | Core, EventBus (read-only subscription) | World tables (`Section 5` of DB Schema) | **Consumes:** `agent.*`, `task.*`, `subagent.*`, `approval.*`, `job.*`<br>**Produces:** `world.*` | **FORBIDDEN** from writing Agent/Security tables |
| **7.13 Progression Domain** (`progression/`) | Player XP (`W29`), Level (`W30`), Quests (`W21`), Achievements, World Skills, Cosmetics. | `ProgressionService` | Core, World, EventBus | `player_progression`, `quests` | **Produces:** `progression.updated` | **FORBIDDEN** from gating Agent/Tools/Compute |
| **7.14 Presentation** (`apps/web/`) | Svelte 5 Dashboard, Quick Control, lazy PixiJS World View, WS client. | HTTP/WS Client | Axum Gateway (`H3`/`H4`) | Browser local UI prefs only | Consumes WS events | **Cannot** execute agent runtime |

---

## 8. Rust Project Structure

### 8.1 Single Crate with Internal Modules vs. Multi-Crate Workspace

**Decision (`PROPOSED`):** Start with **one primary Rust crate** (`crates/craftoria/`) with strict internal module boundaries, inside a Cargo workspace (`Cargo.toml` at root) so future crates (e.g., an optional `craftoria-sdk` or sandbox worker binary) can be added without breaking the MVP (`CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 2.5).

- **Justification:** Avoids premature crate-splitting boilerplate, keeps compile times fast, and still enforces clean visibility (`pub(crate)` vs `pub` service traits).

```text
craftoria/
├── Cargo.toml                  # Workspace root
├── apps/web/                   # Svelte 5 + TypeScript + lazy PixiJS
├── crates/craftoria/
│   ├── Cargo.toml
│   └── src/
│       ├── main.rs             # CLI (Clap) + Server bootstrap
│       ├── lib.rs              # AppState & module exports
│       ├── core/               # Config (Figment), errors, lifecycle, health
│       ├── storage/            # SQLx pool, Serialized Writer, migrations, backups
│       ├── events/             # EventEnvelope, EventBus (broadcast + persistent)
│       ├── observability/      # tracing, metrics, usage_records, K1-K5
│       ├── security/           # AuthN, AuthZ, I1-I10, Approvals, SecretManager
│       ├── api/                # Axum router, middleware, REST handlers, WS Hub
│       ├── agent/              # Runtime, sessions, tasks, orchestrator, subagents
│       ├── providers/          # ProviderRouter, OpenAI, Anthropic, Ollama
│       ├── tools/              # ToolRegistry, D2-D8, MCP client, sandbox runner
│       ├── skills/             # SKILL.md parser, C1-C6, M1
│       ├── memory/             # B1-B6, memories_fts
│       ├── workspace/          # G1-G8, canonical path guard, checkpoints
│       ├── automation/         # Scheduler, cron, hooks, webhooks, workflows, channels
│       ├── world/              # WorldService, WorldEventAdapter, chunk deltas
│       └── progression/        # Player XP, levels, quests, achievements
├── migrations/                 # Forward SQLx SQLite migrations
├── config/                     # Default TOML config templates
├── docker/                     # Dockerfile & compose.yaml
└── tests/                      # API, security, recovery & integration tests
```

```mermaid
flowchart TB
    API["api/ (Axum REST + WS)"] --> AGENT["agent/"] & AUTO["automation/"] & WORLD["world/"] & PROG["progression/"] & SEC["security/"]
    AGENT --> PROV["providers/"] & TOOLS["tools/"] & SKILLS["skills/"] & MEM["memory/"] & WS_MOD["workspace/"] & SEC
    AUTO --> AGENT & SEC
    TOOLS --> WS_MOD & SEC
    WORLD --> EVENTS["events/"]
    PROG --> WORLD
    AGENT & AUTO & TOOLS & SEC & WORLD & PROG --> CORE["core/ + storage/ + observability/"]
```

---

## 9. Frontend Architecture

```mermaid
flowchart TB
    APP["Svelte 5 App Shell (apps/web/src/routes/+layout.svelte)"]
    AUTH["/login"]
    DASH["/dashboard/* (5 Nav Groups — Zero PixiJS)"]
    WORLD_ROUTE["/ (World View) & /map"]
    QCP["Quick Control Popup"]
    PROG["/progression"]

    STORES["Svelte 5 Stores (auth, tasks, approvals, notifications, uiMode, world)"]
    API_C["Typed HTTP Client (fetch + Idempotency-Key)"]
    WS_C["Single WebSocket Client (ws.ts + Reconnect)"]
    PIXI["PixiJS Engine (world/engine.ts — Dynamic import())"]

    APP --> AUTH & DASH & WORLD_ROUTE & PROG
    WORLD_ROUTE --> QCP
    WORLD_ROUTE -->|Lazy import| PIXI
    DASH & QCP & WORLD_ROUTE & PROG --> STORES
    STORES --> API_C & WS_C
```

- **Entry & Routing:** Svelte 5 + TypeScript SPA/SvelteKit static bundle served by Axum (or reverse proxy in dev/prod).
- **PixiJS Isolation (`world/engine.ts`):** Dynamically imported **only** on `/` and `/map`. Exposes `mount()`, `pause()`, `resume()`, `destroy()`. Navigating to `/dashboard` pauses the ticker without unmounting backend state. If WebGL/PixiJS fails, `/` renders a clean text-mode fallback with Dashboard & Quick Control buttons.

---

## 10. Database and Persistence Architecture

Uses SQLite WAL mode with `PRAGMA foreign_keys = ON;` (`CRAFTORIA-DATABASE-SCHEMA.md`, 49 tables + `memories_fts`).

```mermaid
flowchart LR
    SERVICES["Domain Services (Agent, Tools, World, Audit, Scheduler)"]
    READ_POOL["SQLx Read Pool (Multiple Concurrent Readers, WAL)"]
    WRITE_QUEUE["Bounded Write Queue / Serialized Writer Actor (mpsc)"]
    SQLITE["SQLite WAL File (craftoria.db)"]

    SERVICES -->|SELECT Queries| READ_POOL --> SQLITE
    SERVICES -->|Short Atomic Write Txns| WRITE_QUEUE --> SQLITE
```

### 10.1 SQLite Concurrency Strategy

- **Read Pool:** SQLx `SqlitePool` (`max_connections = 8`, `PROPOSED`) handles concurrent non-blocking reads under `journal_mode = WAL` and `synchronous = NORMAL`.
- **Single-Writer Serialization:** To eliminate `SQLITE_BUSY` contention across parallel subagents (`E2`), scheduler jobs (`F1`), audit logs (`I7`), and world updates, all writes pass through short, atomic transactions (`<= 10 ms` target) coordinated by a bounded Tokio write-queue / connection (`max_connections = 1` write pool + `busy_timeout = 5000 ms`, `PROPOSED`).
- **Migrations & Backups:** Forward SQLx migrations run on startup; `M9` backups use `VACUUM INTO` (WAL-safe online snapshot) excluding plaintext secrets.

### 10.2 Persistence Boundaries

- **Persistent (SQLite + Volumes):** `users`, `devices`, `auth_sessions`, `secret_references`, `permission_profiles`, `agents`, `sessions`, `messages`, `tasks`, `task_events`, `subagent_runs`, `tool_executions`, `approvals`, `memories`, `skills`, `scheduled_jobs`, `audit_logs`, `workspaces`, `artifacts`, `checkpoints`, `world_state`, `world_locations`, `world_chunk_deltas`, `world_entities`, `player_state`, `inventory_items`, `quests`, `player_progression`, `custom_map_pins`.
- **Transient (In-Memory):** Active Tokio task handles, SSE/provider stream buffers, `WsHub` subscriber channels, PixiJS camera/render textures.

---

## 11. Internal Event Architecture

```mermaid
flowchart LR
    PROD["Producers (Agent, Tools, Security, Scheduler)"] -->|EventEnvelope| BUS["Internal EventBus (tokio::broadcast)"]
    BUS --> AUDIT["Audit Subscriber (I7)"]
    BUS --> HOOKS["Event Hooks (F4, max_depth)"]
    BUS --> W_ADAPT["World Event Adapter (One-Way)"]
    BUS --> WS_HUB["Axum WsHub (H4)"]
    W_ADAPT -->|world.*| WS_HUB
```

- **Event Envelope:** Matches `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 5.4: `event_id` (UUIDv7), `event_type` (per `CRAFTORIA-API-CONTRACT.md` Section 13.3, e.g., `task.started`, `approval.requested`, `world.activity_started`), `aggregate_id`, `timestamp` (ISO-8601 UTC), `schema_version`, `payload`, `correlation_id`, `causation_id`.
- **Delivery & Failure Isolation:**
  - Persistent domain events (`task_events`, `audit_logs`) are written **inside the same SQLite transaction** as the state change (transactional outbox integrity).
  - Transient broadcast (`tokio::sync::broadcast`, bounded capacity e.g. `1024`) delivers live updates to `WsHub` and `WorldEventAdapter`. Slow world subscribers drop stale visual frames (`Lagged`) rather than blocking Agent Runtime.

### 11.1 Agent-to-World Event Flow

```mermaid
sequenceDiagram
    participant RT as Agent Runtime
    participant DB as SQLite WAL
    participant BUS as EventBus
    participant WA as World Event Adapter
    participant WS as WsHub (H4)

    RT->>DB: Txn: Update tasks + Insert task_events
    RT->>BUS: Publish task.started / approval.requested / task.completed
    par Independent Consumers
        BUS->>WS: Forward task.* / approval.* to Dashboard & Quick Control
    and
        BUS->>WA: Project into world_agent_bindings
        WA->>WS: Emit world.activity_started / world.activity_completed
    end
```

---

## 12. API and Communication Architecture

```mermaid
flowchart LR
    REQ["HTTP / WS Request"] --> TRACE["1. X-Request-Id / X-Correlation-Id"]
    TRACE --> RATE["2. Rate Limiter (governor)"]
    RATE --> AUTHN["3. AuthN Middleware (I8)"]
    AUTHN --> AUTHZ["4. AuthZ Scope Check (I9)"]
    AUTHZ --> VAL["5. Schema & Idempotency-Key Check"]
    VAL --> SVC["6. Domain Service Call"]
    SVC --> REPO["7. SQLx Repository + Error Redaction (I4)"]
```

- **105 REST Endpoints & WS (`CRAFTORIA-API-CONTRACT.md`):** Versioned under `/api/v1/*` (plus OpenAI-compatible `/v1/chat/completions`, `/v1/models`, and `/webhooks/{route_token}`).
- **Thin Handlers:** Axum handlers perform extraction, validation, and response mapping only; all business logic and transactions live in Domain Services.
- **Backward Compatibility:** Additive JSON fields preserve compatibility; breaking changes increment `/api/v2/` cleanly.

---

## 13. Agent Execution Architecture

```mermaid
flowchart TB
    REQ["1-4. API AuthN/AuthZ + Session Resolve"] --> CTX["5. Context & Memory Build (A4, B1-B6, I10)"]
    CTX --> ROUTER["6. Provider Router & Model Select (A6, A7)"]
    ROUTER --> LLM["7-9. Streamed / Complete Model Call"]
    LLM --> DECIDE{"10. Tool Calls?"}
    DECIDE -->|Yes| VAL["11-12. Schema (M7) & Policy Check (I1/I2/D9)"]
    VAL -->|High Risk| APP["13. Approval Gate (I3 -> AWAITING_APPROVAL)"]
    APP -->|Approved| EXEC["14-15. Sandboxed Tool / Subagent (I5, I6, E1)"]
    VAL -->|Low/Permitted| EXEC
    EXEC --> UPDATE["16-17. Update Context & Persist task_events"]
    UPDATE --> ROUTER
    DECIDE -->|No| FINAL["18-21. Persist Final Response, Artifacts, Usage (K5) & Events"]
```

*(Full loop internals, state machine transitions, and multi-agent orchestration rules are specified in `CRAFTORIA-AGENT-RUNTIME-DESIGN.md`.)*

---

## 14. Background Worker and Scheduler Architecture

- **Persistent Scheduler (`F1`–`F7`):** Polls `scheduled_jobs` (`idx_scheduled_jobs_due` on `(status, next_run_at)`). Uses an atomic SQLite transaction to update `last_run_at`/`next_run_at` and insert the `tasks` row so restarts never double-fire a job.
- **Bounded Worker Pools:**
  - Agent/Subagent execution tasks run on Tokio with configurable concurrency semaphores (`E2`).
  - `D4` Process Manager tracks child PIDs and kills process groups on `M4` cancellation or shutdown.
  - `F4` Event Hooks enforce `max_depth >= 1` via `causation_id` to prevent infinite hook loops.

---

## 15. Security Architecture Integration

Translates [CRAFTORIA-SECURITY-ARCHITECTURE.md](./CRAFTORIA-SECURITY-ARCHITECTURE.md) directly into Rust enforcement points:

| Enforcement Point | Security Controls Enforced |
|---|---|
| **Axum Gateway (`api/`)** | `I8` AuthN (Argon2id + SHA-256 session/device tokens), `I9` Scope AuthZ, `governor` rate limits, `Origin` check on WS, `F5` HMAC-SHA256 webhook verification, `H4` `4401` immediate revocation. |
| **Security Engine (`security/`)** | `I1`/`I2` `Prohibited > Deny > Allow > Default Deny`, `I3` parameter-bound `approvals` (never auto-approved on timeout), `E1` `subagent_profile <= parent_profile`. |
| **Tool & Sandbox Runner (`tools/`)** | `D9`/`M7` schema + permission re-check, `env_clear()` stripped env, `D4` process-group timeouts, `D5`/`D6` post-DNS IP-pinned SSRF guard, `D7` untrusted MCP gating. |
| **Workspace Manager (`workspace/`)** | `I6` `canonicalize()` (or nearest existing ancestor) path check before any OS file read/write/delete or Git op; `G7` pre-edit checkpoints. |
| **Secret & Prompt Guard (`I4`, `I10`)** | `secret_references` only in SQLite; OS keychain/vault injection at adapter boundary; central redaction filter on logs/DB/exports; `I10` untrusted content delimiting. |

---

## 16. Local Deployment Architecture

```mermaid
flowchart LR
    BROWSER["Local Browser (127.0.0.1)"] -->|HTTP / WS| BIN["craftoria Rust Binary (127.0.0.1:PORT)"]
    BIN --> DB["SQLite WAL (%LOCALAPPDATA% / ~/.local/share/craftoria)"]
    BIN --> KEY["OS Keychain (Windows Credential Mgr / Linux Secret Service)"]
    BIN --> WS_DIR["Local Project Workspaces"]
    BIN -->|HTTP| OLLAMA["Local Ollama (Optional)"]
    BIN -->|HTTPS| CLOUD["Cloud AI Providers (Optional)"]
```

- Single native binary (`craftoria`), zero Kubernetes/Docker required for local desktop use.
- Binds strictly to `127.0.0.1` by default; binding to `0.0.0.0` automatically enforces `I8` authentication.

---

## 17. Self-Hosted Cloud Architecture

```mermaid
flowchart LR
    USER["Remote Browser / API Client"] -->|HTTPS / WSS| PROXY["Reverse Proxy (Caddy / Nginx — TLS 1.2+)"]
    PROXY -->|Internal Docker Network| APP["Craftoria Container (Non-Root UID)"]
    APP --> VOL_DB["Persistent Volume: /data/craftoria.db"]
    APP --> VOL_WS["Persistent Volume: /workspaces"]
    APP --> SECRETS["Host Env / Docker Secrets (/run/secrets)"]
```

- **Docker Compose:** Two services max (`craftoria` + reverse proxy). Persistent volumes retain SQLite DB, `workspaces/`, `artifacts/`, and `skills/` across container recreations.
- **Deployment Parity:** Identical Rust binary, SQLite schema, API contracts, Agent Runtime, World Simulation, and security policies in both Local and Cloud modes.

---

## 18. Offline and Connectivity Architecture

| Condition | Behavior |
|---|---|
| **No Internet / Cloud Provider Down** | UI opens normally; persisted `sessions`/`messages`, `artifacts`, `workspaces`, `memories`, `audit_logs`, and full World View (`W1`–`W42`) work offline. Local Ollama (`L2`) works normally. |
| **No Model Configured** | Chat input displays *"Configure an AI provider to run tasks"*; Dashboard & World remain fully navigable (`AC-W8-001`). |
| **WebSocket Disconnect** | Exponential backoff reconnect (`1s` → `30s` max) + REST state reconciliation on reconnect (`AC-H4-002`). |

---

## 19. Configuration and Application Lifecycle

```mermaid
flowchart LR
    START["1. Load Figment Config (Defaults -> TOML -> Env -> CLI)"] --> DB_INIT["2. Open SQLite WAL + PRAGMA foreign_keys=ON + Migrate"]
    DB_INIT --> REC["3. Scan Interrupted Tasks (K6) & Reconcile Jobs (F7)"]
    REC --> SERVE["4. Start Scheduler, EventBus & Axum Gateway"]
    SERVE -->|SIGTERM / Ctrl+C| SHUT["5. Stop Ingress -> Cancel/Drain Tasks -> Kill D4 Children -> Checkpoint WAL"]
```

- **Precedence (`L5`):** Compiled Defaults < `config/craftoria.toml` < `CRAFTORIA_*` Env Vars < CLI Flags (`Clap`). Invalid config fails startup cleanly before binding ports.

---

## 20. Observability and Error Handling

- **Tracing & Logs (`K1`–`K3`):** `tracing` spans carry `correlation_id` and `causation_id` across HTTP, Agent Runtime, Tools, and EventBus. All logs pass through `I4` secret redaction.
- **Error Separation:** Operational errors (`502` provider timeout, `SQLITE_BUSY`) are classified separately from expected domain outcomes (`403` policy denial, `409` already decided), never leaking stack traces or SQL internals to clients.
- **Usage & Metrics (`K4`, `K5`):** `usage_records` tracks micro-USD cost and tokens; `GET /api/v1/metrics` exposes active tasks, WS clients, and queue depths.

---

## 21. Performance and Resource Management

- **Separated Resource Budgets (`PROPOSED` — Requires Validation on Intel UHD / Low-RAM):**
  1. **Agent Execution:** Bounded Tokio semaphore (`max_concurrent_tasks`, `max_subagents`), `W42` Compute Budget caps (`compute_budgets`).
  2. **Backend Infrastructure:** SQLx read pool (`8` conns), single serialized writer, bounded `EventBus` (`1024` slots).
  3. **World Simulation:** `2–4 Hz` off-screen NPC/pathfinding throttle, lazy biome chunk loading.
  4. **Frontend Rendering:** Lazy `import()` for PixiJS (0 bytes on `/dashboard`), `< 150 MiB` Dashboard / `< 400 MiB` World View target.

---

## 22. Failure Isolation and Recovery

```mermaid
flowchart TB
    W_FAIL["PixiJS / World View Crash"] -.->|Isolated| FE_TEXT["Text-Mode Fallback + /dashboard"]
    PROV_FAIL["AI Provider Timeout / 429"] -->|A7 Fallback / F8 Retry| TASK_STATE["Task Paused or Failed Cleanly in SQLite"]
    TOOL_FAIL["Tool / Subagent Crash"] -->|D4 Cleanup| AGENT_CONT["Parent Agent Handles Error & Continues"]
    PROC_CRASH["Backend Crash / Restart"] -->|K6 Startup Scan| RECOVER["Interrupted Tasks Marked PAUSED/FAILED; F7 Jobs Reconciled"]
```

| Failure Scenario | Detection | Recovery Strategy & Agent Impact |
|---|---|---|
| **Provider Timeout / 429 / Down** | `reqwest` timeout / HTTP status | Bounded `F8` backoff, `A7` compatible model fallback, or clean `FAILED`/`PAUSED` state. |
| **Tool / Subagent Failure** | Non-zero exit / panic / timeout | `D4` kills child process group; error returned to parent agent; `G7` checkpoint available. |
| **Database Busy / Interruption** | SQLx error | Serialized writer + `5000ms` busy timeout prevents contention; WAL crash-safe. |
| **PixiJS / WebGL Crash** | WebGL `contextlost` / JS `try-catch` | Displays text-mode fallback; backend agents continue 100% uninterrupted. |
| **Unexpected Process Termination** | `K6` startup scan | Tasks left `RUNNING` on boot transition cleanly to `PAUSED` or `FAILED` (never fake `COMPLETED`). |

---

## 23. Testing Architecture

Modules are tested at four isolated boundaries (detailed test cases in `CRAFTORIA-TESTING-STRATEGY.md`):
1. **Unit & Domain Tests:** `permission_profiles` (`Deny > Allow`), `I6` path canonicalization, `A4` context budgeting, `W10` procedural determinism, `W29` XP math.
2. **Repository & Persistence Tests:** SQLite WAL migrations, FK constraints, serialized writer concurrency, `M9` `VACUUM INTO` backup/restore.
3. **API, WS & Security Integration Tests:** Axum `Router` tests (`401`, `403`, `409`, `429`, `Idempotency-Key`, WS `4401`, SSRF, symlink escape, `env_clear()`).
4. **End-to-End & Docker Tests:** Full task lifecycle, container restart persistence, World View lazy-load & fallback.

---

## 24. Architecture Decision Records (ADRs)

| # | Decision | Context & Choice | Alternatives Considered | Trade-Offs & Revisit Condition |
|---:|---|---|---|---|
| **1** | **Modular Monolith** | Single Rust binary with strict internal domain modules. | Microservices from day 1. | **Pros:** Zero RPC overhead, atomic SQLite txns. **Revisit:** Only if scale/untrusted sandboxing requires separate worker daemon. |
| **2** | **Rust Backend** | Memory safety, low RAM, single-binary distribution. | Python / Node.js. | **Pros:** Ideal for local & VPS low-RAM targets. **Cons:** Slower compile times. |
| **3** | **Tokio Runtime** | Industry-standard async I/O for concurrent streams, `D4` processes, `F1` scheduler. | `async-std` / OS threads. | **Pros:** Mature ecosystem with Axum/SQLx. |
| **4** | **Axum Gateway** | Ergonomic tower-middleware HTTP + WebSocket server. | Actix-web / Rocket. | **Pros:** Native Tokio/Tower compatibility. |
| **5** | **Svelte 5 Frontend** | Fine-grained runes reactivity with tiny runtime footprint. | React / Vue. | **Pros:** Fast on low-end laptops; clean TS integration. |
| **6** | **PixiJS Renderer** | Hardware-accelerated 2D WebGL/Canvas sprite & tilemap batching. | Raw Canvas2D / Phaser. | **Pros:** High FPS for 2D pixel art without game-engine bloat. |
| **7** | **SQLite WAL** | Zero-ops embedded DB for both Local and single-VPS Cloud. | PostgreSQL. | **Pros:** Zero external DB container. **Cons:** Single-writer (`Section 10.1`). **Revisit:** Multi-node SaaS. |
| **8** | **SQLx Access Layer** | Async SQLite + checked SQL + forward migrations. | Diesel / SeaORM. | **Pros:** Explicit SQL control & WAL pragma support. |
| **9** | **Internal EventBus** | `tokio::broadcast` + SQLite `task_events` outbox. | Kafka / RabbitMQ. | **Pros:** Zero external broker; preserves loose coupling. |
| **10** | **WebSocket (`H4`)** | Bidirectional streaming (`stream.*`, `approval.requested`, `world.*`). | SSE + polling. | **Pros:** Single socket for chat streams, steering, and world events. |
| **11** | **Local & Cloud Parity** | Identical binary, schema, API, and security engine. | Separate local & cloud codebases. | **Pros:** Bugs fixed once; easy local-to-VPS migration. |
| **12** | **Docker Compose** | Single app container + TLS reverse proxy for VPS. | Kubernetes. | **Pros:** Simple self-hosting (`Section 12.2`). **Revisit:** Multi-tenant cloud. |
| **13** | **Lazy PixiJS Init** | Dynamic `import()` on `/` and `/map`; zero PixiJS on `/dashboard`. | Eager bundle load. | **Pros:** Instant Dashboard load on low-RAM devices. |
| **14** | **Seed + Delta World** | `world_seed` + `world_chunk_deltas` instead of full map snapshots. | Full static tile DB dump. | **Pros:** Tiny DB footprint; deterministic regeneration. |
| **15** | **Agent/World Split** | One-way World Event Adapter; World never mutates `tasks`. | Coupled game-loop agent state. | **Pros:** Agent reliability unaffected by UI/world crashes. |

---

## 25. Feature Traceability — 153 Features

All **111 Agent Features** and **42 World Features** have explicit architectural ownership:

### 25.1 Agent Features (111)

| Category (IDs) | Owning Domain / Module | Supporting Modules | Key DB Entities | API / Event Interface | Classification & Security Boundary |
|---|---|---|---|---|---|
| **A1–A5, A8–A10** (Runtime, Loop, Context, Stream, Sessions) | `agent/` | `providers/`, `tools/`, `memory/`, `security/` | `agents`, `sessions`, `messages`, `tasks`, `task_events` | `/api/v1/sessions*`, `/api/v1/tasks*`, `stream.*`, `task.*` | **Backend** (`I8`/`I9`, `I4` redaction, `I10` context isolation) |
| **A6, A7** (Provider Router, Fallback) | `providers/` | `observability/`, `security/` | `providers`, `models` | `/api/v1/providers*`, `/api/v1/models` | **Backend** (`I4` runtime key injection) |
| **B1–B6** (Persistent, User, Project, Session Memory, Search, Curation) | `memory/` | `workspace/`, `security/` | `memories`, `memories_fts` | `/api/v1/memories*` | **Backend** (`scope_type`/`scope_id` isolation, `I4` scrub) |
| **C1–C6** (SKILL.md, Dynamic Load, Discovery, Install, Validation) | `skills/` | `security/`, `tools/` | `skills` | `/api/v1/skills*`, `skill.proposed` | **Backend** (`C6` validation, `I3` approval, `enabled=0` default) |
| **D1, D9, D10, D11** (Tool Registry, Perms, Discovery, Exec Logs) | `tools/` | `security/`, `observability/` | `tools`, `tool_executions` | `/api/v1/tools*`, `/api/v1/tool-executions`, `tool.*` | **Backend** (`D9` default deny, `I4` redaction) |
| **D2–D4** (FS, Terminal, Process Mgmt) | `tools/` | `workspace/`, `security/` | `tool_executions` | `tool.*` | **Backend** (`I6` canonical path, `I5` `env_clear()` & limits, `I3`) |
| **D5–D6** (Web Fetch, Browser Automation) | `tools/` | `security/`, `workspace/` | `artifacts`, `tool_executions` | `tool.*` | **External Integration** (`I10` untrusted, post-DNS SSRF, `I3`) |
| **D7–D8** (MCP Integration, Custom Tools) | `tools/` | `security/` | `mcp_servers`, `tools` | `/api/v1/mcp-servers*` | **External Integration** (`trust_approved=0`, stripped env, `I10`) |
| **E1–E9** (Subagents, Parallel, Isolation, Roles, Registry, Comm, Lifecycle, Agg, Lineage) | `agent/orchestrator` | `security/`, `observability/` | `agent_roles`, `agents`, `subagent_runs` | `/api/v1/agents*`, `/api/v1/tasks/{id}/delegate`, `subagent.*` | **Backend** (`E1 <= parent`, `E3` isolation, `E9` max depth) |
| **F1–F9** (Cron, Jobs, Background, Hooks, Webhooks, Heartbeat, State, Retry, Pause) | `automation/` | `agent/`, `events/`, `security/` | `scheduled_jobs`, `event_hooks`, `webhooks` | `/api/v1/jobs*`, `/api/v1/hooks*`, `/webhooks/{route_token}`, `job.*` | **Backend / External** (`F5` HMAC + `I10`, `F1` unattended `I3` pause) |
| **G1–G8** (Workspaces, Files, Patch, Git, Artifacts, Context Refs, Checkpoints, Rollback) | `workspace/` | `tools/`, `security/` | `workspaces`, `artifacts`, `checkpoints` | `/api/v1/workspaces*`, `/api/v1/artifacts*`, `/api/v1/checkpoints*` | **Backend** (`I6` canonical root, `I3` on delete/push/rollback) |
| **H1–H2** (Web UI, Chat Interface) | `apps/web/` (Frontend) | `api/` | Browser UI prefs | REST + WS client | **Frontend** (Untrusted client, `H2` XSS sanitize) |
| **H3–H4, H8–H10** (Gateway, WS, Notifications, Multi-Channel, Device Auth) | `api/` & `security/` | `events/`, `automation/` | `devices`, `auth_sessions`, `notifications` | `/api/v1/ws`, `/api/v1/devices*`, `/api/v1/notifications*` | **Infrastructure / Backend** (`I8`/`I9`, `4401` revoke) |
| **H5–H7** (Telegram, Discord, WhatsApp) | `automation/` | `security/`, `api/` | `channel_connections` | `/api/v1/channels*` | **External Integration** (`allowlist_json`, `I4` bot token) |
| **I1–I10** (Profiles, Allow/Deny, Approvals, Secrets, Sandbox, Workspace Iso, Audit, AuthN/Z, Injection) | `security/` | All backend domains | `users`, `secret_references`, `permission_profiles`, `approvals`, `audit_logs` | `/api/v1/approvals*`, `/api/v1/permission-profiles*`, `/api/v1/audit-logs`, `/api/v1/auth/*` | **Backend Security Boundary** (Authoritative enforcement) |
| **J1–J7** (Image Input, Vision, Image Gen, Audio, STT, TTS, Document Proc) | `tools/` & `providers/` | `workspace/`, `apps/web/` | `messages`, `artifacts` | `/api/v1/sessions/{id}/messages` | **Cross-Domain** (`I10` untrusted media, size caps) |
| **K1–K9** (Tracing, Logs, Errors, Metrics, Costs, Recovery, Task State, Health, Debug UI) | `observability/` | `storage/`, `apps/web/` | `usage_records`, `compute_budgets`, `system_events`, `tasks` | `/health`, `/api/v1/system/*`, `/api/v1/usage`, `/api/v1/metrics` | **Infrastructure / Cross-Domain** (`I4` redaction) |
| **L1–L7** (Plugins, Providers, OpenAI API, CLI, Config, Import/Export, SDK) | `core/`, `tools/`, `providers/`, `api/` | `security/`, `storage/` | `plugins`, `providers`, `app_settings` | `/v1/chat/completions`, `/v1/models`, CLI | **Backend / Extensibility** (`L1` `I5`/`I3`, `L6` no secrets) |
| **M1–M9** (Self-Learn Skills, Goals, Clarify, Steering, Batch, Workflows, Schema, Export, Backup) | `agent/`, `skills/`, `automation/`, `storage/` | `security/`, `workspace/` | `goals`, `batches`, `workflows`, `workflow_runs`, `backup_records` | `/api/v1/workflows*`, `/api/v1/batches*`, `/api/v1/backups*` | **Backend / Cross-Domain** (`M1` `I3`, `M9` `backups:admin`) |

### 25.2 World Features (42)

| Feature IDs | Owning Domain / Module | Supporting Modules | Key DB Entities | API / Event Interface | Classification & Boundary |
|---|---|---|---|---|---|
| **W1–W12, W17–W20, W22–W28, W31–W32, W36** (Biomes, Locations, Env, Gen, NPCs, Bosses, Gameplay, Survival, Inventory, Equip, Resources, Day-Night, Mana) | `world/` | `storage/`, `apps/web/world/` | `world_state`, `world_locations`, `world_chunk_deltas`, `world_entities`, `player_state`, `inventory_items`, `custom_map_pins` | `/api/v1/world*`, `world.*` | **World Simulation** (Never gates or alters Agent Domain) |
| **W15–W16, W33–W35** (Pathfinding, Hitbox, Sprite, Spritesheet, Tileset) | `apps/web/world/` & `world/` | Asset bundles | Asset Manifest | Client PixiJS loop | **Frontend / World Simulation** (Lazy-loaded; culled) |
| **W21, W29–W30** (Quest, XP, Level) | `progression/` | `world/`, `events/` | `quests`, `player_progression` | `/api/v1/progression`, `/api/v1/quests*`, `progression.updated` | **World Simulation / Progression** (Idempotent; never gates AI) |
| **W13–W14, W37–W41** (Subagent, Guild, Automation, Worker, Complex Task, Artifact, Workspace projections) | `world/` (`WorldEventAdapter`) | `agent/`, `automation/`, `workspace/` | `world_agent_bindings` | `/api/v1/world/bindings`, `world.activity_*` | **Cross-Domain (One-Way Projection)** (Read-only mirror of backend) |
| **W42** (Compute Budget) | `providers/` & `observability/` | `agent/`, `apps/web/` | `compute_budgets`, `usage_records` | `/api/v1/compute-budgets` | **Backend** (Strictly separate from `W32` Mana) |

---

## 26. Architectural Risks

1. **SQLite Write Bottleneck under Heavy Parallelism:** Mitigated via WAL mode + serialized writer + short transactions; monitor queue depth via `K4`.
2. **Host-Level Shell Execution in Local/Single-Container MVP:** Mitigated via `env_clear()`, `I6` path guard, and `I3` approvals; optional worker container deferred (`OD-SEC-4`).
3. **Low-End Integrated GPU Memory Pressure:** Mitigated via lazy PixiJS `import()`, biome bundle unloading, and text-mode fallback.
4. **LLM Provider Format Drift:** Mitigated via normalized `ProviderRouter` adapter trait and capability checks before fallback.

---

## 27. Implementation Dependencies

- **Phase 1:** `core/`, `storage/` (SQLx + migrations), `api/` (Axum + `I8`/`I9`), `apps/web/` shell (`/dashboard`).
- **Phase 2:** `security/` (`I1`–`I4`, `I6`, `I7`), `providers/`, `agent/`, `tools/`, `memory/`, `workspace/`.
- **Phase 3–4:** `world/`, `progression/`, `WorldEventAdapter`, lazy `apps/web/world/` (PixiJS).
- **Phase 5–8:** `skills/`, `automation/`, `M5`/`M6` workflows/batches, `M9` backup/restore, Docker Compose packaging.

---

## 28. Unresolved Decisions

Consolidated open technical decisions (referencing `SECURITY-ARCH`, `UI-UX-SPEC`, and `WORLD-GAME-DESIGN`):
- `OD-TECH-1`: Concrete Docker MVP sandbox worker vs. main-container restricted process (`OD-SEC-4`).
- `OD-TECH-2`: Docker Cloud encrypted secret vault backend (`OD-SEC-3`).
- `OD-TECH-3`: Plugin runtime (out-of-process RPC vs. WASM) & Ed25519 signing (`OD-SEC-5`).
- `OD-TECH-4`: Localhost `127.0.0.1` login UX (`OD-SEC-1` / `OD-UX-3`) and `auth_sessions` TTL (`OD-SEC-2`).
- `OD-TECH-5`: Global non-auth rate limits, `Idempotency-Key` TTL (`OD-SEC-7`), and `W36`/`W9` backend vs. lazy tick (`OD-WLD-5`).

---

## 29. Implementation Readiness Checklist

- [x] All 8 available source documents reviewed (`ASSET-PRODUCTION-SPECIFICATION.md` noted as postponed).
- [x] Modular monolith Rust structure (`crates/craftoria/src/`) and acyclic dependency direction defined.
- [x] All 14 domain modules and their boundaries, data ownership, and forbidden dependencies specified.
- [x] SQLite WAL single-writer concurrency strategy defined.
- [x] Lazy PixiJS isolation and failure fallback specified.
- [x] Local and Docker Compose cloud deployment parity defined.
- [x] All 15 ADRs and all 153 features mapped.
- [ ] Next P1 deliverables: `CRAFTORIA-AGENT-RUNTIME-DESIGN.md` and `CRAFTORIA-TESTING-STRATEGY.md`.
