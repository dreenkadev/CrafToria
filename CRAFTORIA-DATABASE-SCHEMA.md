# CRAFTORIA — DATABASE SCHEMA & DATA MODEL DESIGN

## 1. Document Metadata

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria Database Schema & Data Model Design |
| **Version / Status** | Draft v0.1 — Database Architecture Specification |
| **Date** | 26 November 2026 |
| **Target Engine** | SQLite (WAL mode, Foreign Keys ON) via Rust SQLx |
| **Source Documents** | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md), [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md), [CRAFTORIA-FEATURE-SPECIFICATIONS.md](./CRAFTORIA-FEATURE-SPECIFICATIONS.md) |
| **Scope** | Complete persistence architecture covering all 153 features (111 Agent + 42 World) |

---

## 2. Executive Summary

This document defines the conceptual, logical, and physical SQLite database architecture for **Craftoria**—an AI Agent Platform with an interactive 2D pixel-art world presentation layer.

- **Single SQLite Database (`PROPOSED` for MVP):** A single primary SQLite database file (running in WAL mode with `PRAGMA foreign_keys = ON` and a serialized Tokio write coordinator) satisfies Craftoria's local and self-hosted Docker Compose MVP requirements without introducing PostgreSQL, Redis, or microservices.
- **Strict Domain Ownership:** Data ownership is cleanly partitioned across **Agent Domain**, **World Domain**, **Progression Domain**, **Artifact Storage**, and **Audit/Security Infrastructure**. Presentation (Svelte 5 / PixiJS) consumes projections and events without owning authoritative execution state.
- **49 Core Tables (+ 1 FTS5 Virtual Table):** Every candidate entity from the domain analysis was evaluated for persistence necessity, preventing both monolithic catch-all tables and over-normalized fragmentation.
- **Key Architectural Guarantees:**
  - Authoritative task, subagent, tool, and job recovery across restarts.
  - Strict separation between **Player XP/Level** (`player_progression`), **Character HP/Mana** (`player_state`), and **AI Token/Cost/Compute Budget** (`usage_records`, `compute_budgets`).
  - Zero plaintext passwords or AI provider API keys stored in the database (`secret_references` only).
  - Hybrid Open World persistence combining deterministic world seeds with chunk/node delta storage (`world_state`, `world_chunk_deltas`).

---

## 3. Database Design Principles

1. **Agent-First Authority:** Backend `tasks`, `task_events`, and `subagent_runs` are the single source of truth for agent work; world tables never alter task outcomes.
2. **Single Primary Owner per Entity:** No two domains share primary write ownership of the same table (`Section 5.3` of Implementation Reference).
3. **Minimal Infrastructure:** SQLite + SQLx inside the Rust modular monolith; no external DB server required for MVP (`Section 2.1`, `Section 14 #10`).
4. **Files on Filesystem, Metadata in SQLite:** Large workspace files, generated artifacts (`G5`), and checkpoint blobs live on the filesystem/Artifact Storage; SQLite stores paths, checksums, and metadata.
5. **Security by Schema & Service:** Secrets are referenced via `secret_references`, never stored in plaintext; passwords and device/session tokens are stored only as cryptographic hashes.
6. **Idempotent Event & Reward Processing:** Event deduplication keys (`event_id`) prevent duplicate XP, quest rewards, or job triggers across restarts and replays.
7. **Short Transactions Only:** Never hold SQLite write transactions open across LLM HTTP calls, tool executions, or network I/O.

---

## 4. Source Documents & Assumptions

All three primary Craftoria documents exist in the repository root and were inspected in full:
- [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md) (architecture, SQLite WAL strategy, 31 initial entities, security, deployment).
- [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md) (official inventory of 111 Agent + 42 World = 153 features).
- [CRAFTORIA-FEATURE-SPECIFICATIONS.md](./CRAFTORIA-FEATURE-SPECIFICATIONS.md) (333 functional requirements, 185 acceptance criteria, open decisions).

**Reconciled Assumptions & Conflicts:**
- **Single-User / Private Scope:** `users` exists for local/owner identity and self-hosted VPS authentication (`I8`), not multi-tenant SaaS or multiplayer/PvP.
- **World Persistence Strategy:** `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` (`Section 15`) marks world persistence strategy as open while requiring persistent `world_state`, `world_entities`, `world_locations`, `player_state`, `inventory`, and `custom_map_pins`. Section 19 of this document recommends **Hybrid Seed + Chunk/Node Delta Storage** (`PROPOSED`).
- **31 Initial Entities Expanded:** The 31 entities in `Section 5.2` of the Implementation Reference were expanded to **49 core tables** to cover all 153 specified features (e.g., `devices`, `auth_sessions`, `secret_references`, `mcp_servers`, `event_hooks`, `webhooks`, `channel_connections`, `batches`, `checkpoints`, `usage_records`, `compute_budgets`, `notifications`, `system_events`, `backup_records`, `world_chunk_deltas`, `world_agent_bindings`, `plugins`).

---

## 5. Architecture Overview

```text
  Svelte 5 / PixiJS Client  <--- HTTP / WS --->  Axum API Gateway (H3/H4)
                                                        |
                                            Application Services
                            +---------------------------+---------------------------+
                            |                           |                           |
                       Agent Domain                World Domain            Progression Domain
                            |                           |                           |
                            +---------------------------+---------------------------+
                                                        |
                                        SQLite Write Coordinator (PROPOSED)
                                           + Read Connection Pool (SQLx)
                                                        |
                                        craftoria.db (SQLite WAL Mode)
                                                        +
                                   Filesystem (Workspaces, Artifacts, Checkpoints)
```

- **Single SQLite File (`craftoria.db`) (`PROPOSED`):** Storing Agent, World, Progression, and Audit tables in one SQLite database enables atomic cross-domain transactions where needed (e.g., recording `system_events` idempotency alongside `player_progression` XP) and simplifies Docker volume backups (`M9`). Splitting into multiple `.db` files merely to mirror Rust modules is explicitly rejected because SQLite does not enforce foreign keys across attached databases.

---

## 6. Domain Ownership & Data Boundaries

| Domain | Owned Tables | Read/Write Rules |
|---|---|---|
| **Agent Domain** | `providers`, `models`, `agent_roles`, `agents`, `skills`, `mcp_servers`, `tools`, `plugins`, `workspaces`, `sessions`, `messages`, `goals`, `tasks`, `task_events`, `subagent_runs`, `tool_executions`, `approvals`, `memories`, `memories_fts`, `scheduled_jobs`, `event_hooks`, `webhooks`, `channel_connections`, `workflows`, `workflow_runs`, `batches`, `checkpoints`, `usage_records`, `compute_budgets` | Sole writer for all agent, task, tool, memory, automation, and compute usage state. |
| **Artifact Storage** | `artifacts` (+ filesystem files) | Owns deliverable metadata and files; World `W40` holds only read-only references. |
| **World Domain** | `world_state`, `world_locations`, `world_chunk_deltas`, `world_entities`, `player_state`, `inventory_items`, `custom_map_pins`, `world_agent_bindings` | Sole writer for simulation state; `world_agent_bindings` is a read-only projection from Agent events. |
| **Progression Domain** | `quests`, `player_progression` | Sole writer for player XP, level, achievements, and world unlocks. Never gates Agent Domain. |
| **Security & Shared Infra** | `users`, `devices`, `auth_sessions`, `secret_references`, `app_settings`, `permission_profiles`, `audit_logs`, `notifications`, `system_events`, `backup_records` | Enforces auth, permissions, audit immutability, event outbox/dedup, and backups. |
| **Presentation Domain** | *(None — no authoritative DB tables)* | Consumes REST/WebSocket projections; stores only transient UI preferences in browser if needed. |

---

## 7. Conceptual Data Model

Evaluation of all candidate entities across groups **A–J**:

### A. Identity & Configuration
- `User` -> **Independent Table (`users`)** (Owner: Shared/Security). Needed for local identity and VPS login (`I8`).
- `Device` -> **Independent Table (`devices`)** (Owner: Security). Tracks paired devices and revocable token hashes (`H10`).
- `AuthSession` -> **Independent Table (`auth_sessions`)** (Owner: Security). Tracks active web/API login sessions (`I8`).
- `Agent` -> **Independent Table (`agents`)** (Owner: Agent). Core configured agent registry (`E5`).
- `AgentRole` -> **Independent Table (`agent_roles`)** (Owner: Agent). Reusable role templates (`E4`).
- `AgentConfiguration` -> **Field (`config_json`) within `agents`**. 1:1 with `agents`; separate table is redundant.
- `PermissionProfile` -> **Independent Table (`permission_profiles`)** (Owner: Security). Named allow/deny/risk profiles (`I1`, `I2`).
- `Provider` -> **Independent Table (`providers`)** (Owner: Agent). Configured AI providers (`A6`, `L2`).
- `ProviderConfiguration` -> **Field (`config_json`) within `providers`**. 1:1 with `providers`.
- `Model` -> **Independent Table (`models`)** (Owner: Agent). Capabilities, context window, pricing per provider (`A6`, `K5`).
- `SecretReference` -> **Independent Table (`secret_references`)** (Owner: Security). Metadata pointer to external/encrypted secret store (`I4`).

### B. Agent Runtime
- `AgentSession` / `Conversation` -> **Merged into `sessions`** (Owner: Agent). Single-user Craftoria sessions are 1:1 with conversations (`A9`).
- `Message` -> **Independent Table (`messages`)** (Owner: Agent). Ordered turns and compaction markers (`A10`).
- `Task` -> **Independent Table (`tasks`)** (Owner: Agent). Logical task, lifecycle status, steering, batch link (`K7`, `A1`).
- `TaskExecution` / `AgentExecution` -> **Merged into `tasks` + `task_events` + `subagent_runs`**. Task state transitions live in `task_events`; delegated runs live in `subagent_runs`.
- `TaskCheckpoint` -> **Covered by `task_events` (execution cursor) + `checkpoints` (workspace file snapshots)**.
- `TaskDependency` -> **Field (`depends_on_json`) in `tasks` / `workflows`**. Avoids extra table for MVP.
- `AgentRelationship` / `Delegation` -> **Covered by `subagent_runs`** (`parent_task_id`, `parent_agent_id`, `root_correlation_id` — `E1`, `E9`).
- `ToolInvocation` -> **Independent Table (`tool_executions`)** (Owner: Agent). Immutable redacted tool logs (`D11`).
- `ApprovalRequest` -> **Independent Table (`approvals`)** (Owner: Security/Agent). Human approval gates (`I3`).

### C. Memory & Skills
- `Memory` -> **Independent Table (`memories`) + `memories_fts`** (Owner: Agent). Persistent scoped memory (`B1`–`B6`).
- `MemoryScope` -> **Fields (`scope_type`, `scope_id`) within `memories`**.
- `MemoryReference` -> **Transient / field in `messages.metadata_json`**.
- `Skill` / `SkillInstallation` -> **Merged into `skills`** (Owner: Agent). Tracks installed/custom/proposed skills (`C1`–`C6`, `M1`).
- `SkillVersion` / `SkillDependency` / `SkillValidation` -> **Fields (`version`, `metadata_json`, `validation_status`, `validation_errors`) within `skills`**.

### D. Tools & Integrations
- `Tool` / `ToolSchema` / `ToolConfiguration` -> **Merged into `tools`** (Owner: Agent). Central `D1` registry with `schema_json` (`M7`) and `config_json`.
- `ToolPermission` -> **Stored as rules inside `permission_profiles.rules_json`** (`I1`, `I2`, `D9`).
- `MCPServer` -> **Independent Table (`mcp_servers`)** (Owner: Agent). External MCP server configs & health (`D7`).
- `Integration` / `ChannelConnection` -> **Independent Table (`channel_connections`)** (Owner: Agent). Telegram/Discord/WhatsApp bindings & allowlists (`H5`–`H7`, `H9`).
- `WebhookEndpoint` -> **Independent Table (`webhooks`)** (Owner: Agent). Authenticated external triggers (`F5`).

### E. Automation & Workflow
- `ScheduledJob` -> **Independent Table (`scheduled_jobs`)** (Owner: Agent). Persistent cron/one-time/recurring jobs (`F1`, `F2`, `F7`).
- `JobExecution` / `JobRun` -> **Tracked via `tasks` (`scheduled_job_id` FK)** + `scheduled_jobs.last_run_at`. Avoids duplicating task state.
- `EventHook` -> **Independent Table (`event_hooks`)** (Owner: Agent). Internal reactive triggers (`F4`).
- `Workflow` / `WorkflowVersion` -> **Independent Table (`workflows`)** with `version` field (Owner: Agent, `M6`).
- `WorkflowStep` -> **Stored in `workflows.definition_json`**.
- `WorkflowExecution` -> **Independent Table (`workflow_runs`)** (Owner: Agent, `M6`).
- `Batch` -> **Independent Table (`batches`)** (Owner: Agent, `M5`).
- `BatchItem` -> **Tracked as `tasks` rows with `batch_id` FK**. Avoids redundant item table.

### F. Workspace & Artifacts
- `Workspace` -> **Independent Table (`workspaces`)** (Owner: Agent, `G1`).
- `WorkspaceMember` -> **Not needed** (single-user/private product).
- `FileMetadata` / `GitRepository` -> **Transient / inspected live on disk (`D2`, `G4`)**. Not mirrored in SQLite to avoid stale FS sync.
- `Artifact` -> **Independent Table (`artifacts`)** (Owner: Artifact Storage, `G5`).
- `ArtifactVersion` -> **Field (`version`, `checksum`) within `artifacts`**.
- `Checkpoint` -> **Independent Table (`checkpoints`)** (Owner: Agent, `G7`, `G8`).
- `BackupRecord` -> **Independent Table (`backup_records`)** (Owner: Shared Infra, `M9`).

### G. Observability & Security
- `AuditLog` -> **Independent Table (`audit_logs`)** (Owner: Audit System, `I7`).
- `SystemEvent` -> **Independent Table (`system_events`)** (Owner: Shared Infra, `Section 5.4`).
- `ExecutionLog` -> **Covered by `tool_executions` (`D11`) + `task_events` (`K7`) + structured stdout/file logs (`K2`)**.
- `Trace` -> **Tracked via `correlation_id` / `causation_id` across `tasks`, `task_events`, `subagent_runs`, `tool_executions`, `system_events` (`K1`)**.
- `ErrorRecord` -> **Stored in `tasks.error_json`, `tool_executions.error_text`, `task_events` (`K3`)**.
- `UsageRecord` -> **Independent Table (`usage_records`)** (Owner: Agent/Observability, `K5`).
- `ApprovalDecision` -> **Fields (`status`, `decided_at`, `decision_note`) within `approvals` (`I3`)**.
- `PermissionRule` -> **Field (`rules_json`) within `permission_profiles`**.
- `Plugin` / `PluginVersion` -> **Independent Table (`plugins`)** with `version` field (`L1`).

### H. World & Simulation
- `World` -> **Independent Table (`world_state`)** (Owner: World, `W6`, `W9`, `W10`, `W25`).
- `WorldRegion` / `Biome` -> **Static/config definitions + unlocked list in `player_progression` (`W1`)**.
- `WorldLocation` -> **Independent Table (`world_locations`)** (Owner: World, `W2`–`W8`, `W41`).
- `WorldChunk` -> **Independent Table (`world_chunk_deltas`)** storing only player/world deltas over deterministic seed (`W10`).
- `WorldEntity` / `EntityState` / `NPC` -> **Merged into `world_entities`** (Owner: World, `W11`, `W12`).
- `ResourceNode` / `WorldObject` / `FarmingPlot` / `CropState` -> **Stored as typed entries in `world_chunk_deltas`** (Owner: World, `W17`, `W19`, `W20`, `W36`).
- `PlayerCharacter` -> **Independent Table (`player_state`)** (Owner: World, `W27`, `W31`, `W32`).
- `Inventory` / `InventoryItem` -> **Independent Table (`inventory_items`)** (Owner: World, `W26`, `W28`).
- `Equipment` -> **Field (`equipped_json`) in `player_state`** referencing `item_id`s (`W27`).
- `CraftingRecipe` -> **Static/config catalog (`W18`)**; `CraftingExecution` is transient/atomic over `inventory_items`.
- `Quest` / `QuestObjective` / `QuestProgress` -> **Merged into `quests`** (`objectives_json`, `progress_json`) (Owner: Progression, `W21`).
- `WorldDiscovery` -> **Covered by `world_locations.discovered` + fog-of-war in `world_chunk_deltas` (`W24`)**.
- `MapPin` -> **Independent Table (`custom_map_pins`)** (Owner: World, `W24`, `Section 8.6`).
- `WorldEvent` -> **Transient PixiJS updates + durable `system_events` / `world_agent_bindings`**.

### I. Progression & Economy
- `PlayerProgression` / `ExperienceRecord` / `PlayerLevel` / `Achievement` / `AchievementProgress` / `Unlock` / `WorldSkill` -> **Consolidated into `player_progression`** (single-player row + JSON collections for unlocked biomes, achievements, cosmetics, world skills) + `quests` (`W29`, `W30`, `Section 8.5`).
- `Reward` -> **Defined in `quests.rewards_json` and awarded idempotently via `system_events` deduplication**.
- `ResourceTransaction` -> **Atomic `inventory_items` updates**; no separate ledger table required for single-player casual inventory.

### J. Agent-World Integration
- `WorldAgentBinding` -> **Independent Table (`world_agent_bindings`)** (Owner: World, read-only projection of `tasks`/`agents`/`subagent_runs`/`artifacts` -> world visuals, `W13`, `W37`–`W40`).
- `AgentWorldEvent` / `WorldActivity` -> **Derived from `system_events` + `world_agent_bindings`**.
- `ArtifactWorldReference` -> **Covered by `world_agent_bindings` (`binding_type = 'artifact'`)**.
- `ComputeBudget` -> **Independent Table (`compute_budgets`)** (Owner: Agent, `W42`).
- `ComputeUsageRecord` -> **Covered by `usage_records` (`K5`)**.

---

## 8. Entity Inventory

| # | Table Name | Domain Owner | Purpose |
|---:|---|---|---|
| 1 | `users` | Security / Shared | Local/owner identity & password hash |
| 2 | `devices` | Security / Shared | Paired client devices & revocable token hashes (`H10`) |
| 3 | `auth_sessions` | Security / Shared | Active authenticated web/API sessions (`I8`) |
| 4 | `secret_references` | Security / Shared | Non-secret metadata pointers to external/encrypted secret store (`I4`) |
| 5 | `app_settings` | Security / Shared | Runtime application settings (`L5`) |
| 6 | `permission_profiles` | Security / Shared | Reusable tool/workspace/risk permission profiles (`I1`, `I2`) |
| 7 | `providers` | Agent | AI provider configurations (`A6`, `L2`) |
| 8 | `models` | Agent | Model capabilities, context windows, and pricing (`A6`, `K5`) |
| 9 | `agent_roles` | Agent | Reusable agent role templates (`E4`) |
| 10 | `agents` | Agent | Configured agents & heartbeat settings (`E5`, `F6`) |
| 11 | `skills` | Agent | Installed, custom, and self-learning skills (`C1`–`C6`, `M1`) |
| 12 | `mcp_servers` | Agent | External MCP server configs & health (`D7`) |
| 13 | `tools` | Agent | Centralized tool registry & JSON schemas (`D1`, `D8`, `M7`) |
| 14 | `plugins` | Agent | Plugin manifests & lifecycle state (`L1`) |
| 15 | `workspaces` | Agent | Project workspace roots & default profiles (`G1`, `I6`) |
| 16 | `sessions` | Agent | Agent conversation sessions & compaction state (`A9`, `H9`) |
| 17 | `messages` | Agent | Ordered conversation turns (`A10`) |
| 18 | `goals` | Agent | Long-horizon user goals (`M2`) |
| 19 | `tasks` | Agent | Authoritative logical tasks & lifecycle states (`A1`, `K7`) |
| 20 | `task_events` | Agent | Immutable task state transitions & trace steps (`K7`, `K1`) |
| 21 | `subagent_runs` | Agent | Delegated subagent runs & parent-child lineage (`E1`, `E9`) |
| 22 | `tool_executions` | Agent | Redacted tool invocation logs (`D11`) |
| 23 | `approvals` | Security / Agent | Explicit human approval gates (`I3`) |
| 24 | `memories` | Agent | Scoped persistent user/project/session memory (`B1`–`B6`) |
| — | `memories_fts` *(FTS5)* | Agent | Full-text search index over `memories` (`B5`, `PROPOSED`) |
| 25 | `scheduled_jobs` | Agent | Persistent cron/one-time/recurring jobs (`F1`, `F2`, `F7`) |
| 26 | `event_hooks` | Agent | Internal event-driven automation hooks (`F4`) |
| 27 | `webhooks` | Agent | External authenticated HTTP webhook endpoints (`F5`) |
| 28 | `channel_connections` | Agent | Telegram/Discord/WhatsApp bindings & allowlists (`H5`–`H7`, `H9`) |
| 29 | `workflows` | Agent | Multi-step workflow pipeline definitions (`M6`) |
| 30 | `workflow_runs` | Agent | Workflow execution instances & step state (`M6`) |
| 31 | `batches` | Agent | Batch execution parent tracking (`M5`) |
| 32 | `artifacts` | Artifact Storage | Authoritative task deliverable metadata (`G5`) |
| 33 | `checkpoints` | Agent | Pre-edit workspace snapshot metadata (`G7`, `G8`) |
| 34 | `audit_logs` | Audit / Security | Append-only security & auth audit trail (`I7`) |
| 35 | `usage_records` | Agent / Observability | Model token & estimated cost accounting (`K5`) |
| 36 | `compute_budgets` | Agent | Token/cost caps & period tracking (`W42`) |
| 37 | `notifications` | Shared Infra | Persistent user alerts & read state (`H8`) |
| 38 | `system_events` | Shared Infra | Durable event log & idempotency deduplication (`Section 5.4`) |
| 39 | `backup_records` | Shared Infra | Backup archive manifests & integrity checksums (`M9`) |
| 40 | `world_state` | World | World seed, world_time, regional weather, global flags (`W6`, `W9`, `W10`, `W25`) |
| 41 | `world_locations` | World | Settlements, caves, dungeons, secret areas, workspace bindings (`W1`–`W8`, `W41`) |
| 42 | `world_chunk_deltas` | World | Hybrid seed + chunk/plot/node/fog-of-war deltas (`W10`, `W17`, `W19`, `W20`, `W24`, `W36`) |
| 43 | `world_entities` | World | Persistent NPCs, bosses, and world objects (`W11`, `W12`) |
| 44 | `player_state` | World | Player coords, HP, Mana, survival meters, equipped gear (`W27`, `W31`, `W32`) |
| 45 | `inventory_items` | World | Player world inventory slots/stacks (`W26`, `W28`) |
| 46 | `custom_map_pins` | World | Persistent user map pins with categories & notes (`W24`) |
| 47 | `quests` | Progression | World & agent-linked quests + idempotent reward claim (`W21`) |
| 48 | `player_progression` | Progression | Player XP, level, unlocks, achievements, world skills (`W29`, `W30`) |
| 49 | `world_agent_bindings` | World | Read-only visual projection of backend tasks/agents/artifacts (`W13`, `W37`–`W40`) |

---

## 9. Entity Relationship Diagrams

### 9.1 Identity, Security & Configuration

```mermaid
erDiagram
    users ||--o{ devices : "pairs"
    users ||--o{ auth_sessions : "opens"
    devices ||--o{ auth_sessions : "authenticates"
    secret_references ||--o{ providers : "secures"
    secret_references ||--o{ webhooks : "signs"
    secret_references ||--o{ channel_connections : "authenticates"
    providers ||--o{ models : "exposes"
    permission_profiles ||--o{ agent_roles : "defaults"
    permission_profiles ||--o{ agents : "constrains"
    permission_profiles ||--o{ workspaces : "defaults"
```

### 9.2 Core Agent Runtime, Sessions & Multi-Agent Execution

```mermaid
erDiagram
    agent_roles ||--o{ agents : "templates"
    workspaces ||--o{ agents : "scopes"
    workspaces ||--o{ sessions : "binds"
    workspaces ||--o{ goals : "contains"
    agents ||--o{ sessions : "runs"
    sessions ||--o{ messages : "stores"
    sessions ||--o{ tasks : "owns"
    goals ||--o{ tasks : "tracks"
    batches ||--o{ tasks : "groups"
    tasks ||--o{ task_events : "records"
    tasks ||--o{ subagent_runs : "delegates"
    agents ||--o{ subagent_runs : "executes"
    tasks ||--o{ tool_executions : "invokes"
    tools ||--o{ tool_executions : "handles"
    tasks ||--o{ approvals : "gates"
```

### 9.3 Memory, Skills, Tools & Automation

```mermaid
erDiagram
    mcp_servers ||--o{ tools : "registers"
    plugins ||--o{ tools : "registers"
    workspaces ||--o{ memories : "isolates"
    sessions ||--o{ memories : "scopes"
    agents ||--o{ scheduled_jobs : "executes"
    workflows ||--o{ scheduled_jobs : "triggers"
    workflows ||--o{ workflow_runs : "instantiates"
    sessions ||--o{ channel_connections : "bridges"
    tasks ||--o{ artifacts : "produces"
    tasks ||--o{ checkpoints : "snapshots"
    workspaces ||--o{ checkpoints : "contains"
```

### 9.4 Observability, Usage & Budgets

```mermaid
erDiagram
    tasks ||--o{ usage_records : "consumes"
    providers ||--o{ usage_records : "bills"
    models ||--o{ usage_records : "prices"
    agents ||--o{ compute_budgets : "caps"
    workspaces ||--o{ compute_budgets : "caps"
    tasks ||--o{ notifications : "alerts"
```

### 9.5 World, Progression & Agent-World Integration

```mermaid
erDiagram
    world_state ||--o{ world_locations : "contains"
    world_state ||--o{ world_chunk_deltas : "modifies"
    world_state ||--o{ custom_map_pins : "annotates"
    world_locations ||--o{ world_entities : "hosts"
    workspaces ||--o{ world_locations : "visualizes"
    tasks ||--o{ quests : "links_optional"
    tasks ||--o{ world_agent_bindings : "projects"
    subagent_runs ||--o{ world_agent_bindings : "projects"
    artifacts ||--o{ world_agent_bindings : "projects"
```

---

## 10. Logical Data Model

### 10.1 Relationship Cardinality Summary

- **One-to-One (1:1):** `world_state` (single world row per private instance), `player_state` (single player character), `player_progression` (single player progression row).
- **One-to-Many (1:N):** `providers` -> `models`; `sessions` -> `messages`, `tasks`; `tasks` -> `task_events`, `subagent_runs`, `tool_executions`, `approvals`, `artifacts`, `checkpoints`, `usage_records`; `workflows` -> `workflow_runs`; `batches` -> `tasks`; `world_locations` -> `world_entities`.
- **Many-to-Many (M:N) & Polymorphic Links:**
  - `agents` <-> `skills` / `tools`: Resolved via `permission_profiles` rules (`rules_json`) and `skills.enabled` / `validation_status` rather than a redundant M:N join table for MVP (`PROPOSED`: add explicit `agent_skills` join table only if per-agent skill overrides exceed profile rules).
  - `world_agent_bindings`: Connects `world_locations` / visual entities to backend `tasks`, `subagent_runs`, `agents`, or `artifacts` via nullable typed FKs (`ON DELETE CASCADE` on projection rows so removing a visual projection never deletes backend records).

### 10.2 Key Entity Logical Specifications

All 49 tables share consistent logical standards:
- **Primary Keys:** `TEXT` UUIDv4/v7 (or fixed singleton `'default'` for single-row `world_state`, `player_state`, `player_progression`).
- **Deletion Behavior:**
  - `tasks` -> `task_events`, `subagent_runs`, `tool_executions`, `approvals`, `world_agent_bindings`: `ON DELETE CASCADE` when a session/task is explicitly purged.
  - `workspaces` -> `memories` (`ON DELETE CASCADE` for project memories), `artifacts` (`ON DELETE SET NULL` so deliverables aren't silently lost).
  - `audit_logs`, `usage_records`, `backup_records`: Retain records (`ON DELETE SET NULL` on optional actor/task FKs) so financial and security history is never silently erased.

---

## 11. Physical SQLite Schema & Data Type Standards

### 11.1 Data Type Standards

| Concept | SQLite Type | Standard / Validation Rule |
|---|---|---|
| **Primary Keys** | `TEXT` | UUIDv7/v4 strings (or `'default'` for singleton tables `world_state`, `player_state`, `player_progression`). |
| **Foreign Keys** | `TEXT` | Matches referenced PK; enforced via `PRAGMA foreign_keys = ON;` on every SQLx connection. |
| **Timestamps** | `TEXT` | ISO-8601 UTC (`YYYY-MM-DDTHH:MM:SS.sssZ`), defaulted via `strftime('%Y-%m-%dT%H:%M:%fZ', 'now')`. |
| **Booleans** | `INTEGER` | `0` (false) or `1` (true) with `CHECK (col IN (0, 1))`. |
| **Enumerations** | `TEXT` | `CHECK (col IN (...))` for stable core states; extensible enums validated in Rust `Serde` + SQLite `TEXT`. |
| **JSON Data** | `TEXT` | Validated by Rust `Serde` before write and checked with `CHECK (json_valid(col))` where SQLite JSON1 is present. |
| **Monetary / Cost** | `REAL` or `INTEGER` | `INTEGER` micro-USD (`1_000_000 = $1.00`, `PROPOSED`) to avoid floating-point rounding drift in cost sums. |
| **Token Counts** | `INTEGER` | Non-negative `INTEGER` with `CHECK (col >= 0)`. |
| **Coordinates** | `REAL` | World `(x, y)` floats in `player_state`/`world_entities`; integer chunk `(cx, cy)` in `world_chunk_deltas`. |
| **Large Files / Blobs** | Filesystem | Workspace files, artifacts (`G5`), and checkpoints (`G7`) live on disk; SQLite stores `storage_path`, `size_bytes`, and `checksum`. |

---

## 12. SQL DDL

The following SQLite DDL is designed for SQLx migrations with `PRAGMA foreign_keys = ON;`.

```sql
PRAGMA foreign_keys = ON;

-- ============================================================
-- 1. IDENTITY, SECURITY & CONFIGURATION
-- ============================================================

CREATE TABLE users (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    is_active INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE devices (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    device_type TEXT NOT NULL CHECK (device_type IN ('browser', 'cli', 'mobile', 'api_client')),
    token_hash TEXT NOT NULL UNIQUE,
    last_seen_at TEXT,
    revoked_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE auth_sessions (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_id TEXT REFERENCES devices(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    expires_at TEXT NOT NULL,
    revoked_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE secret_references (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    backend_type TEXT NOT NULL CHECK (backend_type IN ('os_keychain', 'encrypted_vault', 'env_ref')),
    store_key TEXT NOT NULL,
    masked_preview TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE app_settings (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL CHECK (json_valid(value_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE permission_profiles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    description TEXT,
    rules_json TEXT NOT NULL CHECK (json_valid(rules_json)),
    default_risk_policy TEXT NOT NULL DEFAULT 'ask_medium'
        CHECK (default_risk_policy IN ('auto_low', 'ask_medium', 'ask_all', 'deny_all')),
    is_builtin INTEGER NOT NULL DEFAULT 0 CHECK (is_builtin IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- ============================================================
-- 2. PROVIDERS, AGENTS, SKILLS & TOOLS
-- ============================================================

CREATE TABLE providers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    provider_type TEXT NOT NULL CHECK (provider_type IN ('openai', 'anthropic', 'openai_compatible', 'ollama', 'custom')),
    base_url TEXT,
    secret_ref_id TEXT REFERENCES secret_references(id) ON DELETE SET NULL,
    config_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(config_json)),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    health_status TEXT NOT NULL DEFAULT 'unknown' CHECK (health_status IN ('unknown', 'healthy', 'degraded', 'unreachable')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE models (
    id TEXT PRIMARY KEY,
    provider_id TEXT NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
    model_name TEXT NOT NULL,
    display_name TEXT,
    context_window INTEGER NOT NULL CHECK (context_window > 0),
    supports_streaming INTEGER NOT NULL DEFAULT 1 CHECK (supports_streaming IN (0, 1)),
    supports_tools INTEGER NOT NULL DEFAULT 1 CHECK (supports_tools IN (0, 1)),
    supports_vision INTEGER NOT NULL DEFAULT 0 CHECK (supports_vision IN (0, 1)),
    supports_audio INTEGER NOT NULL DEFAULT 0 CHECK (supports_audio IN (0, 1)),
    input_cost_micro_usd_per_1k INTEGER NOT NULL DEFAULT 0 CHECK (input_cost_micro_usd_per_1k >= 0),
    output_cost_micro_usd_per_1k INTEGER NOT NULL DEFAULT 0 CHECK (output_cost_micro_usd_per_1k >= 0),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    UNIQUE (provider_id, model_name)
);

CREATE TABLE workspaces (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    root_path TEXT NOT NULL UNIQUE,
    description TEXT,
    default_profile_id TEXT REFERENCES permission_profiles(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE agent_roles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    description TEXT,
    system_prompt TEXT NOT NULL,
    default_model_id TEXT REFERENCES models(id) ON DELETE SET NULL,
    default_profile_id TEXT REFERENCES permission_profiles(id) ON DELETE SET NULL,
    is_builtin INTEGER NOT NULL DEFAULT 0 CHECK (is_builtin IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE agents (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    role_id TEXT NOT NULL REFERENCES agent_roles(id) ON DELETE RESTRICT,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    permission_profile_id TEXT NOT NULL REFERENCES permission_profiles(id) ON DELETE RESTRICT,
    preferred_model_id TEXT REFERENCES models(id) ON DELETE SET NULL,
    config_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(config_json)),
    heartbeat_interval_sec INTEGER CHECK (heartbeat_interval_sec IS NULL OR heartbeat_interval_sec > 0),
    last_heartbeat_at TEXT,
    status TEXT NOT NULL DEFAULT 'idle' CHECK (status IN ('idle', 'running', 'paused', 'waiting', 'failed', 'disabled')),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE skills (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    version TEXT NOT NULL DEFAULT '0.1.0',
    description TEXT NOT NULL,
    source_type TEXT NOT NULL CHECK (source_type IN ('builtin', 'custom', 'imported', 'self_learned')),
    file_path TEXT NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(metadata_json)),
    validation_status TEXT NOT NULL DEFAULT 'pending' CHECK (validation_status IN ('pending', 'valid', 'invalid')),
    validation_errors_json TEXT CHECK (validation_errors_json IS NULL OR json_valid(validation_errors_json)),
    approval_status TEXT NOT NULL DEFAULT 'pending' CHECK (approval_status IN ('pending', 'approved', 'rejected')),
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE mcp_servers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    transport_type TEXT NOT NULL CHECK (transport_type IN ('stdio', 'http', 'sse')),
    endpoint_or_cmd TEXT NOT NULL,
    config_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(config_json)),
    secret_ref_id TEXT REFERENCES secret_references(id) ON DELETE SET NULL,
    trust_approved INTEGER NOT NULL DEFAULT 0 CHECK (trust_approved IN (0, 1)),
    health_status TEXT NOT NULL DEFAULT 'unknown' CHECK (health_status IN ('unknown', 'healthy', 'degraded', 'disconnected')),
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE plugins (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    version TEXT NOT NULL,
    manifest_json TEXT NOT NULL CHECK (json_valid(manifest_json)),
    lifecycle_state TEXT NOT NULL DEFAULT 'installed'
        CHECK (lifecycle_state IN ('installed', 'validated', 'active', 'disabled', 'failed', 'removed')),
    sandbox_policy_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(sandbox_policy_json)),
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    installed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE tools (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    source_type TEXT NOT NULL CHECK (source_type IN ('builtin', 'custom', 'mcp', 'plugin')),
    mcp_server_id TEXT REFERENCES mcp_servers(id) ON DELETE CASCADE,
    plugin_id TEXT REFERENCES plugins(id) ON DELETE CASCADE,
    description TEXT NOT NULL,
    schema_json TEXT NOT NULL CHECK (json_valid(schema_json)),
    risk_tier TEXT NOT NULL DEFAULT 'high' CHECK (risk_tier IN ('low', 'medium', 'high', 'prohibited')),
    config_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(config_json)),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- ============================================================
-- 3. SESSIONS, TASKS, MULTI-AGENT & MEMORY
-- ============================================================

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    title TEXT,
    agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    compaction_summary TEXT,
    compacted_until_msg_id TEXT,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'paused', 'archived')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE goals (
    id TEXT PRIMARY KEY,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    description TEXT,
    priority INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'paused', 'completed', 'cancelled')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE workflows (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    version INTEGER NOT NULL DEFAULT 1 CHECK (version > 0),
    description TEXT,
    definition_json TEXT NOT NULL CHECK (json_valid(definition_json)),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE workflow_runs (
    id TEXT PRIMARY KEY,
    workflow_id TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
    trigger_source TEXT NOT NULL CHECK (trigger_source IN ('manual', 'cron', 'event_hook', 'webhook')),
    status TEXT NOT NULL DEFAULT 'running' CHECK (status IN ('running', 'paused', 'awaiting_approval', 'completed', 'failed', 'cancelled')),
    step_states_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(step_states_json)),
    correlation_id TEXT NOT NULL,
    started_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    completed_at TEXT
);

CREATE TABLE batches (
    id TEXT PRIMARY KEY,
    name TEXT,
    total_items INTEGER NOT NULL CHECK (total_items >= 0),
    succeeded_items INTEGER NOT NULL DEFAULT 0 CHECK (succeeded_items >= 0),
    failed_items INTEGER NOT NULL DEFAULT 0 CHECK (failed_items >= 0),
    fail_fast INTEGER NOT NULL DEFAULT 0 CHECK (fail_fast IN (0, 1)),
    status TEXT NOT NULL DEFAULT 'running' CHECK (status IN ('running', 'paused', 'completed', 'failed', 'cancelled')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    completed_at TEXT
);

CREATE TABLE scheduled_jobs (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    job_type TEXT NOT NULL CHECK (job_type IN ('one_time', 'recurring')),
    cron_expr TEXT,
    timezone TEXT NOT NULL DEFAULT 'UTC',
    target_type TEXT NOT NULL CHECK (target_type IN ('agent_task', 'workflow', 'heartbeat')),
    target_id TEXT NOT NULL,
    payload_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(payload_json)),
    misfire_policy TEXT NOT NULL DEFAULT 'skip' CHECK (misfire_policy IN ('skip', 'run_once')),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'paused', 'completed', 'disabled')),
    next_run_at TEXT,
    last_run_at TEXT,
    retry_count INTEGER NOT NULL DEFAULT 0 CHECK (retry_count >= 0),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE tasks (
    id TEXT PRIMARY KEY,
    session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    goal_id TEXT REFERENCES goals(id) ON DELETE SET NULL,
    workflow_run_id TEXT REFERENCES workflow_runs(id) ON DELETE SET NULL,
    batch_id TEXT REFERENCES batches(id) ON DELETE SET NULL,
    scheduled_job_id TEXT REFERENCES scheduled_jobs(id) ON DELETE SET NULL,
    parent_task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    correlation_id TEXT NOT NULL,
    prompt_redacted TEXT NOT NULL,
    plan_json TEXT CHECK (plan_json IS NULL OR json_valid(plan_json)),
    depends_on_json TEXT CHECK (depends_on_json IS NULL OR json_valid(depends_on_json)),
    status TEXT NOT NULL DEFAULT 'CREATED'
        CHECK (status IN ('CREATED', 'PLANNING', 'AWAITING_APPROVAL', 'RUNNING', 'PAUSED', 'WAITING_FOR_INPUT', 'COMPLETED', 'FAILED', 'CANCELLED')),
    iteration_count INTEGER NOT NULL DEFAULT 0 CHECK (iteration_count >= 0),
    result_summary TEXT,
    error_json TEXT CHECK (error_json IS NULL OR json_valid(error_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    completed_at TEXT
);

CREATE TABLE messages (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    seq_no INTEGER NOT NULL CHECK (seq_no >= 0),
    role TEXT NOT NULL CHECK (role IN ('user', 'assistant', 'system', 'tool')),
    content_redacted TEXT NOT NULL,
    attachments_json TEXT CHECK (attachments_json IS NULL OR json_valid(attachments_json)),
    metadata_json TEXT CHECK (metadata_json IS NULL OR json_valid(metadata_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (session_id, seq_no)
);

CREATE TABLE task_events (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    seq_no INTEGER NOT NULL CHECK (seq_no >= 0),
    event_type TEXT NOT NULL,
    from_status TEXT,
    to_status TEXT,
    payload_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(payload_json)),
    correlation_id TEXT NOT NULL,
    causation_id TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (task_id, seq_no)
);

CREATE TABLE subagent_runs (
    id TEXT PRIMARY KEY,
    parent_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    child_task_id TEXT NOT NULL UNIQUE REFERENCES tasks(id) ON DELETE CASCADE,
    parent_agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
    child_agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
    role_id TEXT NOT NULL REFERENCES agent_roles(id) ON DELETE RESTRICT,
    permission_profile_id TEXT NOT NULL REFERENCES permission_profiles(id) ON DELETE RESTRICT,
    root_correlation_id TEXT NOT NULL,
    depth INTEGER NOT NULL DEFAULT 1 CHECK (depth >= 1),
    brief TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'RUNNING'
        CHECK (status IN ('CREATED', 'RUNNING', 'PAUSED', 'WAITING_FOR_INPUT', 'AWAITING_APPROVAL', 'COMPLETED', 'FAILED', 'CANCELLED')),
    result_summary TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    completed_at TEXT
);

CREATE TABLE tool_executions (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE RESTRICT,
    tool_id TEXT NOT NULL REFERENCES tools(id) ON DELETE RESTRICT,
    args_redacted_json TEXT NOT NULL CHECK (json_valid(args_redacted_json)),
    output_redacted TEXT,
    error_text TEXT,
    status TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'denied', 'running', 'succeeded', 'failed', 'timed_out')),
    duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
    correlation_id TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE approvals (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    tool_execution_id TEXT REFERENCES tool_executions(id) ON DELETE SET NULL,
    action_type TEXT NOT NULL CHECK (action_type IN ('tool_call', 'skill_activation', 'plugin_activation', 'git_remote', 'rollback')),
    risk_tier TEXT NOT NULL CHECK (risk_tier IN ('medium', 'high')),
    summary TEXT NOT NULL,
    payload_redacted_json TEXT NOT NULL CHECK (json_valid(payload_redacted_json)),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'approved', 'denied', 'cancelled')),
    decision_note TEXT,
    decided_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE memories (
    id TEXT PRIMARY KEY,
    scope_type TEXT NOT NULL CHECK (scope_type IN ('user', 'project', 'agent', 'session')),
    scope_id TEXT NOT NULL,
    content_redacted TEXT NOT NULL,
    tags_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(tags_json)),
    source_session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    expires_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE VIRTUAL TABLE memories_fts USING fts5 (
    content_redacted,
    content='memories',
    content_rowid='rowid'
);

-- ============================================================
-- 4. AUTOMATION HOOKS, CHANNELS, ARTIFACTS & CHECKPOINTS
-- ============================================================

CREATE TABLE event_hooks (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    event_type TEXT NOT NULL,
    filter_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(filter_json)),
    action_type TEXT NOT NULL CHECK (action_type IN ('agent_task', 'workflow', 'notification')),
    target_id TEXT NOT NULL,
    max_depth INTEGER NOT NULL DEFAULT 3 CHECK (max_depth >= 1),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE webhooks (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    route_token TEXT NOT NULL UNIQUE,
    secret_ref_id TEXT NOT NULL REFERENCES secret_references(id) ON DELETE RESTRICT,
    target_type TEXT NOT NULL CHECK (target_type IN ('agent_task', 'workflow')),
    target_id TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE channel_connections (
    id TEXT PRIMARY KEY,
    channel_type TEXT NOT NULL CHECK (channel_type IN ('telegram', 'discord', 'whatsapp')),
    external_chat_id TEXT NOT NULL,
    session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    secret_ref_id TEXT REFERENCES secret_references(id) ON DELETE SET NULL,
    allowlist_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(allowlist_json)),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (channel_type, external_chat_id)
);

CREATE TABLE artifacts (
    id TEXT PRIMARY KEY,
    task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    filename TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    storage_path TEXT NOT NULL UNIQUE,
    checksum_sha256 TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE checkpoints (
    id TEXT PRIMARY KEY,
    task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    snapshot_path TEXT NOT NULL,
    affected_paths_json TEXT NOT NULL CHECK (json_valid(affected_paths_json)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- ============================================================
-- 5. OBSERVABILITY, AUDIT, USAGE & BACKUPS
-- ============================================================

CREATE TABLE audit_logs (
    id TEXT PRIMARY KEY,
    actor_type TEXT NOT NULL CHECK (actor_type IN ('user', 'device', 'agent', 'system', 'webhook')),
    actor_id TEXT,
    action TEXT NOT NULL,
    target_resource TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('allow', 'deny', 'approve', 'revoke', 'error')),
    metadata_redacted_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(metadata_redacted_json)),
    correlation_id TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE usage_records (
    id TEXT PRIMARY KEY,
    task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    agent_id TEXT REFERENCES agents(id) ON DELETE SET NULL,
    provider_id TEXT REFERENCES providers(id) ON DELETE SET NULL,
    model_id TEXT REFERENCES models(id) ON DELETE SET NULL,
    input_tokens INTEGER NOT NULL DEFAULT 0 CHECK (input_tokens >= 0),
    output_tokens INTEGER NOT NULL DEFAULT 0 CHECK (output_tokens >= 0),
    estimated_cost_micro_usd INTEGER NOT NULL DEFAULT 0 CHECK (estimated_cost_micro_usd >= 0),
    is_estimated INTEGER NOT NULL DEFAULT 0 CHECK (is_estimated IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE compute_budgets (
    id TEXT PRIMARY KEY,
    scope_type TEXT NOT NULL CHECK (scope_type IN ('global', 'agent', 'workspace', 'task')),
    scope_id TEXT NOT NULL,
    period TEXT NOT NULL CHECK (period IN ('per_task', 'daily', 'monthly')),
    max_tokens INTEGER CHECK (max_tokens IS NULL OR max_tokens > 0),
    max_cost_micro_usd INTEGER CHECK (max_cost_micro_usd IS NULL OR max_cost_micro_usd > 0),
    action_on_exceed TEXT NOT NULL DEFAULT 'pause' CHECK (action_on_exceed IN ('pause', 'fail')),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (scope_type, scope_id, period)
);

CREATE TABLE notifications (
    id TEXT PRIMARY KEY,
    category TEXT NOT NULL CHECK (category IN ('task', 'approval', 'input', 'system', 'budget')),
    severity TEXT NOT NULL CHECK (severity IN ('info', 'warning', 'error')),
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    target_ref TEXT,
    read_at TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE system_events (
    event_id TEXT PRIMARY KEY,
    event_type TEXT NOT NULL,
    source_domain TEXT NOT NULL CHECK (source_domain IN ('agent', 'world', 'progression', 'security', 'infra')),
    aggregate_id TEXT NOT NULL,
    schema_version INTEGER NOT NULL DEFAULT 1 CHECK (schema_version >= 1),
    payload_json TEXT NOT NULL CHECK (json_valid(payload_json)),
    correlation_id TEXT NOT NULL,
    causation_id TEXT,
    delivery_status TEXT NOT NULL DEFAULT 'pending' CHECK (delivery_status IN ('pending', 'processed', 'failed')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE backup_records (
    id TEXT PRIMARY KEY,
    archive_path TEXT NOT NULL,
    checksum_sha256 TEXT NOT NULL,
    craftoria_version TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    includes_secrets_encrypted INTEGER NOT NULL DEFAULT 0 CHECK (includes_secrets_encrypted IN (0, 1)),
    status TEXT NOT NULL CHECK (status IN ('created', 'verified', 'restored', 'failed')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- ============================================================
-- 6. WORLD, PROGRESSION & AGENT-WORLD INTEGRATION
-- ============================================================

CREATE TABLE world_state (
    id TEXT PRIMARY KEY DEFAULT 'default' CHECK (id = 'default'),
    world_seed INTEGER NOT NULL,
    world_time_minutes INTEGER NOT NULL DEFAULT 480 CHECK (world_time_minutes >= 0),
    day_count INTEGER NOT NULL DEFAULT 1 CHECK (day_count >= 1),
    current_weather TEXT NOT NULL DEFAULT 'Clear'
        CHECK (current_weather IN ('Clear', 'Cloudy', 'Rain', 'Thunderstorm', 'Snow', 'Fog', 'Heatwave')),
    flags_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(flags_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE world_locations (
    id TEXT PRIMARY KEY,
    world_id TEXT NOT NULL DEFAULT 'default' REFERENCES world_state(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    location_type TEXT NOT NULL
        CHECK (location_type IN ('Village', 'Town', 'Hub', 'Cave', 'Dungeon', 'Secret Area', 'Mine', 'Ruins', 'Outpost', 'Boss Arena')),
    biome TEXT NOT NULL
        CHECK (biome IN ('Meadow', 'Forest', 'Coast', 'Swamp', 'Desert', 'Snowfield', 'Enchanted Forest', 'Volcanic')),
    pos_x REAL NOT NULL,
    pos_y REAL NOT NULL,
    discovered INTEGER NOT NULL DEFAULT 0 CHECK (discovered IN (0, 1)),
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(metadata_json))
);

CREATE TABLE world_chunk_deltas (
    id TEXT PRIMARY KEY,
    world_id TEXT NOT NULL DEFAULT 'default' REFERENCES world_state(id) ON DELETE CASCADE,
    area_id TEXT NOT NULL DEFAULT 'overworld',
    chunk_x INTEGER NOT NULL,
    chunk_y INTEGER NOT NULL,
    delta_type TEXT NOT NULL CHECK (delta_type IN ('fog_of_war', 'resource_node', 'farm_plot', 'tile_mod')),
    delta_json TEXT NOT NULL CHECK (json_valid(delta_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (world_id, area_id, chunk_x, chunk_y, delta_type)
);

CREATE TABLE world_entities (
    id TEXT PRIMARY KEY,
    location_id TEXT REFERENCES world_locations(id) ON DELETE SET NULL,
    area_id TEXT NOT NULL DEFAULT 'overworld',
    entity_type TEXT NOT NULL CHECK (entity_type IN ('npc', 'boss', 'monster', 'animal', 'world_object')),
    name TEXT NOT NULL,
    pos_x REAL NOT NULL,
    pos_y REAL NOT NULL,
    state_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(state_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE player_state (
    id TEXT PRIMARY KEY DEFAULT 'default' CHECK (id = 'default'),
    area_id TEXT NOT NULL DEFAULT 'overworld',
    pos_x REAL NOT NULL DEFAULT 0.0,
    pos_y REAL NOT NULL DEFAULT 0.0,
    return_area_id TEXT,
    return_x REAL,
    return_y REAL,
    hp INTEGER NOT NULL DEFAULT 100 CHECK (hp >= 0),
    max_hp INTEGER NOT NULL DEFAULT 100 CHECK (max_hp > 0),
    mana INTEGER NOT NULL DEFAULT 50 CHECK (mana >= 0),
    max_mana INTEGER NOT NULL DEFAULT 50 CHECK (max_mana > 0),
    stamina INTEGER NOT NULL DEFAULT 100 CHECK (stamina >= 0),
    hunger INTEGER NOT NULL DEFAULT 100 CHECK (hunger >= 0),
    thirst INTEGER NOT NULL DEFAULT 100 CHECK (thirst >= 0),
    temperature REAL NOT NULL DEFAULT 20.0,
    equipped_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(equipped_json)),
    status_effects_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(status_effects_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE inventory_items (
    id TEXT PRIMARY KEY,
    slot_index INTEGER NOT NULL UNIQUE CHECK (slot_index >= 0),
    item_id TEXT NOT NULL,
    category TEXT NOT NULL,
    quantity INTEGER NOT NULL CHECK (quantity > 0),
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(metadata_json))
);

CREATE TABLE custom_map_pins (
    id TEXT PRIMARY KEY,
    world_id TEXT NOT NULL DEFAULT 'default' REFERENCES world_state(id) ON DELETE CASCADE,
    area_id TEXT NOT NULL DEFAULT 'overworld',
    pos_x REAL NOT NULL,
    pos_y REAL NOT NULL,
    category TEXT NOT NULL,
    label TEXT NOT NULL,
    notes TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE quests (
    id TEXT PRIMARY KEY,
    quest_type TEXT NOT NULL CHECK (quest_type IN ('world', 'agent_linked')),
    linked_task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    description TEXT,
    status TEXT NOT NULL DEFAULT 'available' CHECK (status IN ('available', 'active', 'completed', 'failed')),
    objectives_json TEXT NOT NULL CHECK (json_valid(objectives_json)),
    rewards_json TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(rewards_json)),
    reward_claimed_event_id TEXT UNIQUE,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    completed_at TEXT
);

CREATE TABLE player_progression (
    id TEXT PRIMARY KEY DEFAULT 'default' CHECK (id = 'default'),
    player_xp INTEGER NOT NULL DEFAULT 0 CHECK (player_xp >= 0),
    player_level INTEGER NOT NULL DEFAULT 1 CHECK (player_level >= 1),
    unlocked_biomes_json TEXT NOT NULL DEFAULT '["Meadow"]' CHECK (json_valid(unlocked_biomes_json)),
    achievements_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(achievements_json)),
    cosmetics_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(cosmetics_json)),
    world_skills_json TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(world_skills_json)),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE world_agent_bindings (
    id TEXT PRIMARY KEY,
    binding_type TEXT NOT NULL CHECK (binding_type IN ('worker', 'subagent', 'dungeon', 'boss', 'automation', 'artifact')),
    task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    subagent_run_id TEXT REFERENCES subagent_runs(id) ON DELETE CASCADE,
    agent_id TEXT REFERENCES agents(id) ON DELETE CASCADE,
    artifact_id TEXT REFERENCES artifacts(id) ON DELETE CASCADE,
    location_id TEXT REFERENCES world_locations(id) ON DELETE SET NULL,
    visual_state TEXT NOT NULL,
    last_event_id TEXT,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

-- ============================================================
-- 7. INDEXES
-- ============================================================

CREATE INDEX idx_devices_user ON devices(user_id);
CREATE INDEX idx_auth_sessions_token ON auth_sessions(token_hash);
CREATE INDEX idx_models_provider ON models(provider_id);
CREATE INDEX idx_agents_role ON agents(role_id);
CREATE INDEX idx_sessions_agent ON sessions(agent_id);
CREATE INDEX idx_sessions_workspace ON sessions(workspace_id);
CREATE INDEX idx_messages_session_seq ON messages(session_id, seq_no);
CREATE INDEX idx_tasks_status_created ON tasks(status, created_at);
CREATE INDEX idx_tasks_session ON tasks(session_id);
CREATE INDEX idx_tasks_parent ON tasks(parent_task_id);
CREATE INDEX idx_tasks_correlation ON tasks(correlation_id);
CREATE INDEX idx_task_events_task_seq ON task_events(task_id, seq_no);
CREATE INDEX idx_subagent_runs_parent ON subagent_runs(parent_task_id);
CREATE INDEX idx_tool_executions_task ON tool_executions(task_id, created_at);
CREATE INDEX idx_approvals_status ON approvals(status, created_at);
CREATE INDEX idx_memories_scope ON memories(scope_type, scope_id);
CREATE INDEX idx_scheduled_jobs_due ON scheduled_jobs(status, next_run_at);
CREATE INDEX idx_artifacts_task ON artifacts(task_id);
CREATE INDEX idx_checkpoints_workspace ON checkpoints(workspace_id, created_at);
CREATE INDEX idx_audit_logs_created ON audit_logs(created_at);
CREATE INDEX idx_usage_records_task ON usage_records(task_id);
CREATE INDEX idx_usage_records_created ON usage_records(created_at);
CREATE INDEX idx_notifications_unread ON notifications(read_at, created_at);
CREATE INDEX idx_system_events_status ON system_events(delivery_status, created_at);
CREATE INDEX idx_world_locations_type_biome ON world_locations(location_type, biome);
CREATE INDEX idx_world_chunk_deltas_lookup ON world_chunk_deltas(area_id, chunk_x, chunk_y);
CREATE INDEX idx_world_entities_area ON world_entities(area_id, entity_type);
CREATE INDEX idx_quests_status_type ON quests(status, quest_type);
CREATE INDEX idx_world_agent_bindings_task ON world_agent_bindings(task_id);
```

---

## 13. Index Strategy

Indexes are created selectively for high-frequency query paths while avoiding over-indexing write-heavy log tables:

| Index Name | Table | Columns | Supported Query Pattern |
|---|---|---|---|
| `idx_messages_session_seq` | `messages` | `(session_id, seq_no)` | Paginated conversation history (`A10`) |
| `idx_tasks_status_created` | `tasks` | `(status, created_at)` | Startup crash recovery (`K6`), active task dashboard |
| `idx_tasks_correlation` | `tasks` | `(correlation_id)` | Distributed tracing (`K1`, `K9`) |
| `idx_task_events_task_seq` | `task_events` | `(task_id, seq_no)` | Chronological task timeline (`K7`, `K9`) |
| `idx_subagent_runs_parent` | `subagent_runs` | `(parent_task_id)` | Parent-child tree & cascading cancel (`E9`) |
| `idx_tool_executions_task` | `tool_executions` | `(task_id, created_at)` | Tool audit & Debugging UI (`D11`, `K9`) |
| `idx_approvals_status` | `approvals` | `(status, created_at)` | Pending approval queue (`I3`) |
| `idx_memories_scope` | `memories` | `(scope_type, scope_id)` | Scoped memory isolation & retrieval (`B5`, `B6`) |
| `idx_scheduled_jobs_due` | `scheduled_jobs` | `(status, next_run_at)` | Scheduler polling for due jobs (`F1`, `F2`, `F7`) |
| `idx_audit_logs_created` | `audit_logs` | `(created_at)` | Time-ordered security audit review (`I7`) |
| `idx_usage_records_created` | `usage_records` | `(created_at)` | Daily/monthly `W42` Compute Budget & `K5` cost aggregation |
| `idx_world_chunk_deltas_lookup` | `world_chunk_deltas` | `(area_id, chunk_x, chunk_y)` | Viewport chunk streaming (`W6`, `W10`) |
| `idx_quests_status_type` | `quests` | `(status, quest_type)` | HUD active quest display (`W21`) |
| `idx_world_agent_bindings_task` | `world_agent_bindings` | `(task_id)` | Reconciling world worker visuals on WS reconnect (`W38`) |

**Read vs. Write Trade-Off:** Append-heavy tables (`audit_logs`, `tool_executions`, `usage_records`, `task_events`) have at most 1–2 targeted indexes to minimize B-tree write amplification under SQLite's single-writer lock.

---

## 14. Constraints & Referential Integrity

- **SQLite-Enforced:** Primary keys, `FOREIGN KEY` constraints (`PRAGMA foreign_keys = ON`), `UNIQUE` constraints (preventing duplicate `seq_no`, `reward_claimed_event_id`, `system_events.event_id`), `CHECK` constraints (enum values, non-negative counters, `json_valid`).
- **Application-Enforced (Rust):**
  - Valid task lifecycle state-machine transitions (`CREATED` -> `PLANNING` -> `RUNNING` etc., `Section 4.2`).
  - Canonical workspace path validation (`I6`) and secret redaction (`I4`) prior to SQLite writes.
  - Subagent permission non-escalation (`E1` <= parent/profile) and `Prohibited` tool blocking (`I2`).
  - Cross-domain non-coupling: progression/survival services never issue writes to `tasks`.

---

## 15. Agent Task Persistence

Craftoria explicitly separates six concepts rather than collapsing them into one record (`Part VII 7.1`):

1. **User Request (`messages`):** The raw conversational turn or trigger payload in `messages`.
2. **Agent Session (`sessions`):** Long-lived conversational container binding `agent_id` and `workspace_id`.
3. **Logical Task (`tasks`):** Authoritative unit of work (`CREATED` -> `PLANNING` -> `AWAITING_APPROVAL`/`WAITING_FOR_INPUT`/`PAUSED`/`RUNNING` -> `COMPLETED`/`FAILED`/`CANCELLED`), storing `plan_json`, `iteration_count`, `result_summary`, and `error_json`.
4. **Execution Step History (`task_events`) & Delegated Runs (`subagent_runs`):** Immutable, sequence-numbered (`seq_no`) state transitions and parent-child subagent delegations (`parent_task_id`, `child_task_id`, `root_correlation_id`).
5. **Tool Invocations (`tool_executions`) & Approvals (`approvals`):** Individual tool calls with redacted args/outputs and explicit human approval gates.
6. **Final Deliverables (`artifacts`):** Persistent files produced by the task in Artifact Storage.

**Crash / Restart Recovery (`K6`):**
On startup, the backend queries `tasks` where `status IN ('CREATED', 'PLANNING', 'RUNNING')` (`idx_tasks_status_created`) and reconciles `subagent_runs` and `approvals`. Tasks in `AWAITING_APPROVAL` or `WAITING_FOR_INPUT` remain paused until user action. Orphaned `RUNNING` tasks are either resumed from their last committed `task_events` checkpoint or transitioned to `PAUSED` (`OPEN DECISION` on default auto-resume vs. pause policy), never falsely marked `COMPLETED`.

---

## 16. Conversation & Memory Persistence

Craftoria strictly distinguishes **Conversation History** from **Persistent Memory** (`Part VII 7.2`):
- **Conversation History (`messages`):** Append-only, `seq_no`-ordered transcript of every turn in a `session`. When `A5` Context Compaction runs, the summary is saved in `sessions.compaction_summary` + `compacted_until_msg_id` while **all raw `messages` remain intact** in SQLite.
- **Persistent Memory (`memories` + `memories_fts`):** Curated, distilled knowledge explicitly scoped via `(scope_type, scope_id)`:
  - `user`: Personal preferences (`B2`).
  - `project`: Workspace conventions/decisions (`scope_id = workspace_id`, `B3`), isolated by `I6`.
  - `agent`: Agent-specific learned notes.
  - `session`: Temporary working notes (`B4`), never auto-promoted to permanent memory without curation (`B6`).
- **Search & Isolation:** `B5` queries join `memories_fts` with `memories` using mandatory `WHERE scope_type = ? AND scope_id = ?` predicates (`idx_memories_scope`), guaranteeing zero cross-workspace or cross-session leakage.

---

## 17. Automation & Scheduling Persistence

- **Durable Schedule State (`scheduled_jobs`):** Every cron (`F1`), one-time (`F2`), and interval job persists `cron_expr`, `timezone`, `misfire_policy`, `status` (`active`/`paused`/`completed`/`disabled`), `next_run_at`, and `last_run_at` in SQLite (`F7`). In-memory-only Tokio timers are prohibited (`Part VII 7.3`).
- **Duplicate Execution Prevention After Crash/Restart:**
  1. Scheduler polls `SELECT ... FROM scheduled_jobs WHERE status = 'active' AND next_run_at <= ?` (`idx_scheduled_jobs_due`).
  2. Inside a single short SQLite transaction, the scheduler atomically checks `next_run_at <= now`, updates `last_run_at = now` and computes/writes the new `next_run_at` (or sets `status = 'completed'` for `one_time`), and inserts the new `tasks` row (`scheduled_job_id`).
  3. Because both the job cursor update and task creation commit atomically, a restart immediately afterward will never re-fire the same scheduled slot.

---

## 18. Event Persistence

Events follow the `Section 5.4` Event Model (`event_id`, `event_type`, `source_domain`, `aggregate_id`, `schema_version`, `payload_json`, `correlation_id`, `causation_id`):
- **Persisted Events (`system_events` & `task_events`):** Lifecycle transitions (`task.created`, `task.completed`, `task.failed`, `subagent.spawned`, `artifact.created`, `approval.requested`), security/audit events (`audit_logs`), and progression reward triggers.
- **Transient Events (Not Persisted):** High-frequency PixiJS animation frames, particle VFX, cursor/camera movement, and token-by-token WebSocket stream chunks (`A8` persists only the final assembled message in `messages`).
- **Deduplication & Idempotency:** `system_events.event_id` is a `PRIMARY KEY`, and `quests.reward_claimed_event_id` is `UNIQUE`. Replaying an event after a crash or network retry is a safe idempotent no-op.

---

## 19. World Persistence

### 19.1 Strategy Evaluation (`Part VII 7.5`)

| Strategy | Pros | Cons | Verdict |
|---|---|---|---|
| **1. Seed-only procedural** | Tiny storage | Cannot persist player-harvested nodes, tilled farm plots, or fog of war | Rejected |
| **2. Full world chunk snapshots** | Simple lookup | Huge SQLite bloat for an 8-biome Hybrid Open World; slow writes | Rejected |
| **3. Hybrid Seed + Chunk/Node Deltas (`PROPOSED`)** | Compact DB, deterministic base terrain, fast viewport queries, clean sub-area support | Requires deterministic generator + delta merge layer on chunk load | **Recommended (`PROPOSED`)** |

### 19.2 Data Separation in Hybrid Persistence

- **Generated World Data (Derived, Not Stored):** Base biome terrain, flora, and procedural cave layouts derived deterministically from `world_state.world_seed` (`W10`).
- **Persistent Player Changes (`world_chunk_deltas`, `inventory_items`, `player_state`, `custom_map_pins`):** Only *modified* tiles, depleted/respawning resource nodes, planted/watered farm plots (`W17`, `W36`), cleared fog-of-war masks (`W24`), inventory, and user map pins are written to SQLite.
- **Temporary Simulation State (In-Memory Only):** Active PixiJS particle effects, monster patrol ticks, and animation frame cursors.
- **Discoverable Content (`world_locations`):** Authored/generated settlements, caves, dungeons, and secret areas (`discovered = 0/1`) ensuring rare locations are only revealed via exploration (`W7`).
- **Agent Activity Visualization (`world_agent_bindings`):** Read-only projection mapping backend tasks/subagents/artifacts to world entities.

---

## 20. Agent-World Integration Persistence

`world_agent_bindings` bridges backend truth and world visuals without coupling them:
- **Event Translation:**
  - `task.created` -> optional `quests` (`quest_type = 'agent_linked'`) + `world_agent_bindings` (`worker` / `dungeon`).
  - `subagent.spawned` -> `world_agent_bindings` (`binding_type = 'subagent'`).
  - `artifact.created` -> `world_agent_bindings` (`binding_type = 'artifact'`, `artifact_id`).
  - `usage_records` inserted -> `compute_budgets` (`W42`) evaluated against real token/cost sums.
- **Isolation Guarantee:** `world_agent_bindings` uses `ON DELETE CASCADE` from `tasks`/`subagent_runs`/`artifacts`, so deleting or resetting world visuals never deletes or mutates backend tasks, and world animation failures never write to `tasks`.
- **Reconnect Recovery:** If WebSocket events are missed, the client reconciles `world_agent_bindings` directly from backend `tasks` and `artifacts` state via REST (`H3`).

---

## 21. Progression Data Separation

Progression (`player_progression`, `quests`) is physically and logically separated from Agent Execution (`tasks`, `usage_records`, `compute_budgets`):
- **Player XP & Level (`player_progression`):** Tracks `player_xp`, `player_level`, `unlocked_biomes_json`, `achievements_json`, `cosmetics_json`, `world_skills_json`. Only gates world biomes (`W1`) and world cosmetics.
- **Character HP & Mana (`player_state`):** Tracks `hp`, `mana`, `stamina`, `hunger`, `thirst`, `temperature`. Never touches `tasks` or `compute_budgets`.
- **Agent Tokens & Compute Budget (`usage_records`, `compute_budgets`):** Tracks real `input_tokens`, `output_tokens`, `estimated_cost_micro_usd`, and hard/soft execution caps (`W42`).

---

## 22. SQLite WAL & Concurrency Strategy

- **Why WAL Mode:** `PRAGMA journal_mode = WAL;` allows concurrent readers (Web UI queries, Debugging UI, World Map reads) to proceed without blocking a writer, and improves fsync throughput.
- **Single-Writer Reality:** SQLite WAL still allows **only one writer at a time**. In a multi-agent Tokio runtime (`E2` parallel subagents + `D11` tool logs + `K7` task events + `W36` farm ticks), concurrent direct writes from many Tokio tasks will trigger `SQLITE_BUSY` errors.
- **Proposed Concurrency Architecture (`PROPOSED`):**
  1. **SQLx Read Pool:** Multiple read-only connections for queries (`PRAGMA query_only = ON` on read pool if desired).
  2. **Serialized Write Coordinator:** A single dedicated Tokio writer task (or bounded single-connection write pool + `mpsc` write channel) that serializes write transactions, eliminating `SQLITE_BUSY` lock contention across parallel agents.
  3. **Busy Timeout:** `PRAGMA busy_timeout = 5000;` (5 seconds `PROPOSED`) as a safety net for external CLI/backup connections.
  4. **WAL Checkpoint Policy:** Monitor WAL file size; run periodic `PRAGMA wal_checkpoint(PASSIVE);` (and `TRUNCATE` on graceful shutdown) so the `-wal` file does not grow unbounded.
- **Initialization & Shutdown:** On startup, run `PRAGMA foreign_keys = ON;`, `PRAGMA journal_mode = WAL;`, `PRAGMA synchronous = NORMAL;` (`PROPOSED` for WAL), `PRAGMA quick_check;` (`Section 4.1`), and SQLx migrations. On shutdown, drain the write coordinator, run `wal_checkpoint(TRUNCATE)`, and close pools cleanly.

---

## 23. Transaction Boundaries

All multi-row state changes execute inside short, atomic SQLite transactions (`BEGIN IMMEDIATE` on the write coordinator):
- **Task Creation:** Insert `tasks` + initial `task_events` (`seq_no = 0`) + optional `system_events` atomically.
- **Subagent Delegation (`E1`):** Insert child `tasks` + `subagent_runs` + `task_events` atomically.
- **Approval Decision (`I3`):** Update `approvals.status` + update `tasks.status` + append `audit_logs` + append `task_events` atomically.
- **Scheduled Job Trigger (`F1`–`F7`):** Update `scheduled_jobs` (`last_run_at`, `next_run_at`) + insert `tasks` atomically.
- **Crafting (`W18`) & Inventory (`W26`):** Verify & deduct ingredient rows + add/increment output row in `inventory_items` atomically.
- **Idempotent Progression Reward (`W21`, `W29`):** Insert `system_events` / set `quests.reward_claimed_event_id` + update `player_progression.player_xp` atomically.

**Strict Rule:** Never hold a SQLite transaction open while calling an AI provider (`Reqwest`), waiting for a terminal command (`D3`), or awaiting human input (`M3`, `I3`).

---

## 24. Security & Data Protection

1. **No Plaintext Passwords or Tokens:** `users.password_hash` stores Argon2id hashes (`PROPOSED`). `devices.token_hash` and `auth_sessions.token_hash` store cryptographic hashes (e.g., SHA-256 of high-entropy tokens).
2. **Secret References (`secret_references`):** Provider keys, webhook signing secrets, and channel bot tokens are **never** stored in plaintext in SQLite. SQLite stores only `secret_references` (`backend_type`, `store_key`, `masked_preview`), while actual secret material lives in the OS keychain (Local) or an encrypted vault / env-keyed secret store (`OPEN DECISION`).
3. **Sensitive Execution Data:** `tool_executions`, `messages`, `memories`, `task_events`, and `audit_logs` store only `*_redacted` text after passing `I4` secret scrubbing.
4. **Workspace & Authorization Boundaries:** UUID primary keys never imply authorization (`Part IX`); every API/agent query enforces `I8`/`I9` caller checks and `I6` canonical workspace boundaries.
5. **Local & Cloud Database File Access:** In Local mode, restrict `craftoria.db` file permissions to the OS user (`0600` on Unix/Docker). In Docker Compose VPS mode (`Section 12.1`), store SQLite on a private persistent volume without exposing the DB file directly over the network.
6. **Encryption at Rest Evaluation:** Standard SQLite does **not** encrypt database files automatically. For MVP, OS/disk encryption + restricted file permissions + `secret_references` isolation are recommended (`PROPOSED`), avoiding SQLCipher complexity unless an explicit compliance requirement arises (`OPEN DECISION`).

---

## 25. Data Retention

| Data Category | Classification | Proposed Policy (`PROPOSED` unless noted) |
|---|---|---|
| `audit_logs` | **Permanent / Compliance** | Never silently deleted by agents (`Part VIII 8.4`); user/operator exportable (`M8`) with optional manual archival. |
| `users`, `devices`, `agents`, `permission_profiles`, `workspaces`, `skills`, `workflows`, `world_state`, `player_progression`, `custom_map_pins` | **Permanent / User-Managed** | Retained indefinitely until explicitly modified or deleted by the user. |
| `sessions`, `messages`, `tasks`, `artifacts` | **User-Deletable** | Retained indefinitely until user deletes/archives (`A10`, `G5`). |
| `memories` | **User-Curated / Expirable** | Permanent unless `expires_at` is set (for temporary `session` scope) or edited/deleted (`B6`). |
| `tool_executions`, `task_events`, `system_events`, `usage_records` | **Archivable** | `OPEN DECISION — Target value requires confirmation.` (`PROPOSED`: retain 90–365 days or export/prune via CLI). |
| `checkpoints` (`G7`) | **Expirable** | `OPEN DECISION — Target value requires confirmation.` (`PROPOSED`: keep last N checkpoints or cap disk usage per workspace). |
| `auth_sessions`, `notifications` | **Expirable** | Expired `auth_sessions` pruned periodically; read `notifications` prunable after configurable age. |
| `backup_records` | **Retention-Tracked** | Keep metadata for active backups per rotation policy (`M9`). |

---

## 26. Migration & Versioning Strategy

- **SQLx Migrations (`migrations/`):** Sequential, forward-only versioned SQL files (`0001_initial_schema.sql`, `0002_...`) tracked in SQLx's `_sqlx_migrations` table (`Section 2.5`, `Section 5.1`).
- **Startup Upgrade Flow:**
  1. Check current schema version vs. binary expected version.
  2. Before applying destructive/complex migrations, automatically create a verified pre-migration SQLite backup (`M9`, `Part X 10.3`).
  3. Run pending migrations inside SQLite transactions (note: DDL in SQLite is transactional).
  4. On failure, roll back transaction, log error (`K3`), and halt startup cleanly so operator can restore the pre-migration backup.
- **Migration Rules:** Prefer additive, forward-compatible changes (`ADD COLUMN` with defaults, new tables/indexes). Because SQLite has limited `ALTER TABLE` support for dropping/altering constraints, constraint changes use the standard SQLite 12-step table-rebuild pattern inside a transaction (`PRAGMA foreign_keys = OFF` only within the controlled migration transaction + `PRAGMA foreign_key_check` before commit). Do not assume automatic down-migrations are safe once data has transformed (`Part X 10.2`).

---

## 27. Backup & Restore

- **SQLite Online Backup (WAL-Safe):** Never copy `craftoria.db` alone while active (`Section 5.1`, `Part XI`). Use SQLite's online backup API (`VACUUM INTO '...'` or `sqlite3_backup` via SQLx/rusqlite) to produce a self-contained, WAL-consistent database snapshot.
- **Full Backup Scope (`Section 12.3`, `M9`):** Packages:
  1. Consistent SQLite DB snapshot (`craftoria.db`).
  2. Configured `workspaces` (`G1`).
  3. `artifacts` directory (`G5`).
  4. Non-secret `config/` TOML files (`L5`).
  5. User-managed `skills` (`C5`).
  6. Manifest (`backup_records`: `craftoria_version`, `schema_version`, SHA-256 checksums).
- **Secrets Handling (`Section 12.3`):** Secrets are **excluded** from ordinary backups (never stored in plaintext). Optional encrypted secret export requires explicit user passphrase (`OPEN DECISION`).
- **Cross-Filesystem Consistency:** Because SQLite and external workspace/artifact files cannot share a single OS-level atomic transaction, backup pauses new mutating tasks or records a consistent point-in-time manifest and verifies checksums on restore (`Part XI`).
- **Restore Sequence:** Stop runtime -> verify archive checksums & `schema_version` -> restore DB + files to staging -> swap atomically -> run `PRAGMA integrity_check;` & `K8` health check.

---

## 28. Performance Considerations

- **Low-Memory & Constrained Hardware:** Single SQLite DB with bounded SQLx pool size, FTS5 in-DB search (`memories_fts`) instead of external vector DBs, and streaming `M8` exports prevent RAM spikes.
- **Large Histories & Logs:** `messages` (`idx_messages_session_seq`) and `tool_executions` (`idx_tool_executions_task`) use composite `(parent_id, seq/created_at)` indexes for O(log N) keyset pagination.
- **World Chunk Loading:** `world_chunk_deltas` (`idx_world_chunk_deltas_lookup`) loads only deltas within the active PixiJS camera viewport (`W6`), avoiding full-world scans.
- **Unconfirmed Budgets (`OPEN DECISION — Target value requires confirmation.`):** Exact SQLx pool sizes, WAL checkpoint byte thresholds, max stored tool-output bytes, and query latency budgets must be benchmarked on target low-end hardware (`Section 10.3`).

---

## 29. Open Decisions & Proposed Recommendations

| Item | Classification | Notes |
|---|---|---|
| Single `craftoria.db` SQLite file in WAL mode | `CONFIRMED` / `PROPOSED` | SQLite WAL is `CONFIRMED` (`Section 5.1`); single-file + serialized write coordinator is `PROPOSED`. |
| Hybrid Seed + `world_chunk_deltas` world persistence | `PROPOSED` | Resolves `Section 15` open decision with concrete, compact design (`Section 19`). |
| `memories_fts` (SQLite FTS5) for `B5` & `C4` search | `PROPOSED` | Avoids heavyweight vector DB dependencies in MVP. |
| Integer micro-USD for `models` & `usage_records` costs | `PROPOSED` | Prevents floating-point rounding drift. |
| Concrete `secret_references` encrypted vault for Docker VPS | `OPEN DECISION` | OS keychain (Local) vs. env-keyed encrypted vault (VPS). |
| Encryption at rest (SQLCipher) vs. OS/volume encryption | `OPEN DECISION` | Recommended OS/volume encryption for MVP (`Section 24`). |
| Exact retention periods for `tool_executions`, `checkpoints`, `usage_records` | `OPEN DECISION` | Target values require confirmation (`Section 25`). |
| SQLx pool size, WAL checkpoint threshold & busy timeout tuning | `OPEN DECISION` | Target values require target-device benchmarking (`Section 28`). |

---

## 30. Database Verification Checklist & 153-Feature Coverage Audit

### 30.1 Schema & Reliability Audit Summary

- **Core Tables Defined:** **49** (+ **1** FTS5 virtual table `memories_fts`).
- **Explicit Indexes Defined:** **29**.
- **Foreign Key Relationships:** **65** `REFERENCES` constraints verified in SQLite with `PRAGMA foreign_keys = ON`.
- **Mermaid ER Diagrams:** **5** logical diagrams covering all domains.
- **SQLite DDL Validation:** Verified executable in SQLite in-memory engine with zero syntax or FK errors.

### 30.2 Complete 153-Feature Data Requirement Audit

Every one of the **153 features** (`111` Agent + `42` World) is accounted for below:

| Feature Range | Persistence Classification & Supporting Tables / Rationale |
|---|---|
| `A1`–`A3`, `A9`–`A10` | **Persistent:** `tasks`, `task_events`, `tool_executions`, `sessions`, `messages`. |
| `A4`, `A5`, `A8` | **Hybrid (Transient + Persistent):** `A4` prompt assembly & `A8` token stream are transient in Tokio; `A5` compaction summary persists in `sessions`, final turn in `messages`. |
| `A6`, `A7` | **Config-Backed + Event-Logged:** Reads `providers`, `models`, `app_settings`; logs fallback switches in `task_events`. |
| `B1`–`B6` | **Persistent:** `memories` + `memories_fts` (`scope_type`, `scope_id`). |
| `C1`–`C6` | **Persistent:** `skills` (`validation_status`, `approval_status`, `enabled`); `C2`/`C3` loaded skill sets are transient per turn. |
| `D1`, `D7`, `D8`, `D9`–`D11` | **Persistent:** `tools`, `mcp_servers`, `permission_profiles`, `tool_executions`. |
| `D2`–`D6` | **Transient Execution + Persistent Logs:** OS file/process/HTTP/browser execution is runtime-transient; every call logs to `tool_executions`. |
| `E1`, `E3`–`E9` | **Persistent:** `subagent_runs`, `agents`, `agent_roles`, `tasks`, `task_events`. |
| `E2` | **Transient Concurrency + Persistent State:** Tokio parallel scheduling is transient; branch states persist in `subagent_runs`/`tasks`. |
| `F1`–`F2`, `F4`–`F7` | **Persistent:** `scheduled_jobs`, `event_hooks`, `webhooks`, `agents` (heartbeat), `tasks`. |
| `F3`, `F8`, `F9` | **State-Backed:** Tokio background execution & backoff sleeps are transient; state/retry counts/pause state persist in `tasks` & `scheduled_jobs`. |
| `G1`, `G5`, `G7`, `G8` | **Persistent:** `workspaces`, `artifacts` (+ disk), `checkpoints` (+ disk), `audit_logs` (on rollback). |
| `G2`–`G4`, `G6` | **Filesystem-Backed / Transient:** Live file edits, patches, Git repos, and context refs operate on workspace disk (`G1`); tool actions log to `tool_executions`. |
| `H1`–`H4` | **Transient Transport + Persistent State:** Svelte/PixiJS UI, Axum routes, and WS connections are transient; messages/events persist in `messages`/`system_events`. |
| `H5`–`H7`, `H8`–`H10` | **Persistent:** `channel_connections`, `notifications`, `sessions`, `devices`. |
| `I1`–`I4`, `I6`–`I10` | **Persistent:** `permission_profiles`, `approvals`, `secret_references`, `workspaces`, `audit_logs`, `users`, `auth_sessions`, `devices`. |
| `I5` | **Transient Sandbox + Persistent Policy:** OS/container sandbox process is transient; policy lives in `permission_profiles` / `plugins`, violations in `audit_logs`. |
| `J1`–`J7` | **Transient Processing + Persistent Refs/Artifacts:** Media decoding/encoding is transient; attachments reference `messages`, generated media saves to `artifacts`, usage logs to `usage_records`. |
| `K1`–`K9` | **Persistent + Runtime Metrics:** `task_events` (`correlation_id`), `usage_records`, `tasks`, `tool_executions`, `audit_logs`; `K2` stdout logs & `K4`/`K8` live counters/probes are runtime-transient. |
| `L1`–`L3`, `L5` | **Persistent:** `plugins`, `providers`, `models`, `app_settings`; `L3` HTTP server is transient gateway over persisted data. |
| `L4`, `L6`, `L7` | **No Dedicated Table Required:** `L4` CLI & `L7` SDK are developer/operator interfaces; `L6` Import/Export serializes/validates existing entities (`agents`, `skills`, `workflows`, `permission_profiles`). |
| `M1`–`M9` | **Persistent:** `M1` (`skills`, `approvals`), `M2` (`goals`, `tasks`), `M3`–`M4` (`tasks`, `task_events`), `M5` (`batches`, `tasks`), `M6` (`workflows`, `workflow_runs`), `M7` (`tools`), `M9` (`backup_records`); `M8` Data Export streams existing tables. |
| `W1`–`W12`, `W14`, `W17`–`W22`, `W24`–`W31` | **Persistent:** `world_state`, `world_locations`, `world_chunk_deltas`, `world_entities`, `player_state`, `inventory_items`, `custom_map_pins`, `quests`, `player_progression`. |
| `W13`, `W37`–`W41` | **Projected Persistent + Transient:** `world_agent_bindings`, `world_locations.workspace_id`, `system_events`; live PixiJS animations are transient. |
| `W15`, `W16`, `W23`, `W33`–`W35` | **Static Assets / Transient Simulation:** `W15` pathfinding, `W16` hitboxes, `W23` combat ticks are transient simulation over static `W33`–`W35` Asset Manifest/map files; outcomes (`W22` loot, `W31` HP) persist in `inventory_items`/`player_state`. |
| `W32` | **Persistent (World-Only):** `player_state.mana` (strictly isolated from `usage_records` and `compute_budgets`). |
| `W36` | **Persistent:** `world_chunk_deltas` (`delta_type = 'farm_plot'`). |
| `W42` | **Persistent (Agent-Only):** `compute_budgets` + `usage_records` (strictly isolated from `W32` Mana). |
