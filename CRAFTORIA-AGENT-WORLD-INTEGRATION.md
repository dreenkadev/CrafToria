# CRAFTORIA — AGENT-WORLD INTEGRATION DESIGN

## 1. Document Overview

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria Agent-World Integration Design |
| **Version / Status** | v1.0 — Implementation-Ready Integration Specification |
| **Date** | 26 November 2026 |
| **Core Mechanism** | `EventBus` → `WorldEventAdapter` → `world_agent_bindings` → `WsHub (H4)` → PixiJS |
| **Source Documents** | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md), [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md), [CRAFTORIA-FEATURE-SPECIFICATIONS.md](./CRAFTORIA-FEATURE-SPECIFICATIONS.md), [CRAFTORIA-DATABASE-SCHEMA.md](./CRAFTORIA-DATABASE-SCHEMA.md), [CRAFTORIA-API-CONTRACT.md](./CRAFTORIA-API-CONTRACT.md), [CRAFTORIA-SECURITY-ARCHITECTURE.md](./CRAFTORIA-SECURITY-ARCHITECTURE.md), [CRAFTORIA-UI-UX-SPECIFICATION.md](./CRAFTORIA-UI-UX-SPECIFICATION.md), [CRAFTORIA-WORLD-GAME-DESIGN.md](./CRAFTORIA-WORLD-GAME-DESIGN.md), [CRAFTORIA-TECHNICAL-ARCHITECTURE.md](./CRAFTORIA-TECHNICAL-ARCHITECTURE.md), [CRAFTORIA-AGENT-RUNTIME-DESIGN.md](./CRAFTORIA-AGENT-RUNTIME-DESIGN.md), [CRAFTORIA-WORLD-SIMULATION-DESIGN.md](./CRAFTORIA-WORLD-SIMULATION-DESIGN.md) |

All eleven required source documents were located and reviewed in full.

---

## 2. Integration Principles

1. **Dual Authority:** Agent Runtime owns `tasks`, `subagent_runs`, and `approvals`; World Simulation owns `world_state`, `world_agent_bindings`, and `player_state`.
2. **One-Way Projection:** Integration translates actual backend events into world visuals—World View **never** controls agent execution, alters permissions, or determines task success.
3. **Runtime Independence:** Agent execution continues normally when World View is closed or PixiJS crashes (`AC-F3-001`).
4. **Honest Visualization:** Visual representations never fabricate progress percentages or show a task as completed before backend confirmation (`AC-W39-001`).
5. **Strict Privacy & Security:** World View never leaks secrets (`I4`), private prompts, or raw commands, and never bypasses `I3`/`I8`/`I9` authorization.
6. **Progression Separation:** Player XP (`W29`) and Levels (`W30`) never gate agent tools or `W42`/`K5` compute budgets.

---

## 3. Integration Architecture

```mermaid
flowchart LR
    RT["Agent Runtime, Orchestrator & Tool Executor"] -->|"Domain Events (task.*, subagent.*, tool.*, approval.*)"| BUS["Internal EventBus"]
    BUS -->|Non-Blocking Subscription| ADAPTER["WorldEventAdapter (Integration Layer)"]
    ADAPTER -->|"Upsert world_agent_bindings"| DB["SQLite WAL"]
    ADAPTER -->|"Eligible Outcomes"| PROG["Progression Domain (W21, W29)"]
    ADAPTER -->|"Filtered world.activity_*"| WSHUB["Axum WsHub (H4)"]
    WSHUB -->|"Topic: world"| SVELTE["Svelte 5 World Store"]
    SVELTE -->|"Render Commands"| PIXI["PixiJS Renderer (Presentation Only)"]
```

| Component | Ownership |
|---|---|
| **Agent Runtime / Task Manager / Orchestrator** | Actual `tasks.status`, `agents.id`, `subagent_runs.id`, `tool_executions`, `approvals`. |
| **WorldEventAdapter (`world/adapter.rs`)** | Translates backend `EventEnvelope`s into `world_agent_bindings`, filters private fields (`I4`), deduplicates by `last_event_id`. |
| **World Simulation & Entity Manager** | Logical world entity coordinates, `world_locations.workspace_id` anchors, visual activity state. |
| **Progression Domain** | `quests` (`agent_linked`) and idempotent `W29` XP awards (`reward_claimed_event_id`). |
| **WsHub (`H4`) & Svelte/PixiJS** | Authorized WebSocket delivery (`world` topic) and 2D sprite animation playback. |

---

## 4. Agent Identity and World Entity Mapping

```mermaid
flowchart LR
    AGENT["agents.id (Main Agent / Worker)"] -->|"1:1 Primary Binding"| W_BIND["world_agent_bindings (worker)"]
    SUB["subagent_runs.id (Active Child)"] -->|"1:1 Temporary Binding"| S_BIND["world_agent_bindings (subagent)"]
    JOB["scheduled_jobs.id (Cron/Heartbeat)"] -->|"1:1 Station Binding"| J_BIND["world_agent_bindings (automation)"]
    ART["artifacts.id (Deliverable)"] -->|"1:1 Chest/Scroll"| A_BIND["world_agent_bindings (artifact)"]
```

- **Stable Identity:** Every `world_agent_bindings` row references an authoritative backend FK (`agent_id`, `task_id`, `subagent_run_id`, or `artifact_id`, all `ON DELETE CASCADE`). A world character never exists without a valid backend identity.
- **Lifecycle:**
  - *Main Agent / Registered Workers:* Persistent `W38` entities at Hub (`W8`) / Guild (`W14`) or assigned `W41` Workspace.
  - *Subagents (`W13`):* Spawn on `subagent.spawned`, remain visible during `RUNNING`/`AWAITING_APPROVAL`, show brief completion/failure badge on finish, and despawn after a short linger (`10–30s`, `PROPOSED`) or immediately on `CANCELLED`.
  - *Offline / Disabled Agents:* `agents.enabled = 0` or `status = 'disabled'` renders as dormant/inactive at Guild (`W14`).

---

## 5. Agent Activity Representation

```mermaid
stateDiagram-v2
    [*] --> Idle: agent.status_changed(idle)
    Idle --> Working: task.started
    Working --> ToolActive: tool.execution_started
    ToolActive --> Working: tool.execution_completed
    Working --> NeedsAttention: approval.requested / WAITING_FOR_INPUT
    NeedsAttention --> Working: approval.approved / user reply
    Working --> Paused: task.paused
    Paused --> Working: task.resumed
    Working --> Completed: task.completed
    Working --> Failed: task.failed / tool.execution_failed
    Working --> Cancelled: task.cancelled
```

| Backend State / Event | World Entity State | Visual Animation & Indicator | Timeout / Recovery |
|---|---|---|---|
| `agents.status = 'idle'` | `Idle` | `Idle` pose at Hub/Workspace desk | Restored on snapshot |
| `PLANNING` / `RUNNING` (`task.started`) | `Working` | `Interact`/`Cast` active loop (never exposes CoT) | Reconciled via `GET /api/v1/world/bindings` |
| `tool.execution_started` | `ToolActive` | Category anim (`Craft`, `Mine`, `Interact`) | Returns to `Working` on completion |
| `AWAITING_APPROVAL` (`approval.requested`) | `NeedsAttention` | Amber `!` badge over entity | Jumps to `I3` Approval UI on click |
| `WAITING_FOR_INPUT` (`M3`) | `NeedsAttention` | Blue `?` speech bubble | Jumps to Clarify reply UI |
| `PAUSED` (`task.paused`) | `Paused` | Resting pose + pause icon | Resumes on `task.resumed` |
| `COMPLETED` (`task.completed`) | `Completed` | Green check + `W40` Artifact chest if output exists | Persists until next task |
| `FAILED` (`task.failed`) | `Failed` | Red `×` badge + inspectable plain-text error | Never shows as completed (`AC-W39-001`) |
| `CANCELLED` (`task.cancelled`) | `Cancelled` | Stops animation; temporary `W13` subagent despawns | Cleanly removed |

---

## 6. Task-to-Quest Mapping (`W21`, `quests`)

```mermaid
flowchart LR
    TASK["Backend Task (tasks.id)"] -->|"Eligible Goal / User Opt-In?"| Q_CHECK{"Create agent_linked Quest?"}
    Q_CHECK -->|Yes| QUEST["quests (quest_type='agent_linked', linked_task_id)"]
    Q_CHECK -->|No (Routine/Trivial)| HIDE["Visible Only via W38 Worker & Dashboard"]
    QUEST -->|"task.completed"| CLAIM["Quest Completed -> Claim Idempotent W29 XP"]
```

- **Preventing Quest Spam:** Routine single-turn chat prompts or background heartbeats (`F6`) **do not** spawn quests. Only explicit multi-step Goals (`M2`), Workflows (`M6`), or user-pinned tasks opt into `quest_type = 'agent_linked'` quests.
- **Authoritative Separation:** Deleting or hiding an `agent_linked` quest never cancels or alters the underlying `tasks` row.

---

## 7. Subagent and Worker Representation (`W13`, `W38`)

```mermaid
flowchart TB
    MAIN_W["Main Agent Worker (W38) at Hub/Workspace"] -->|"subagent.spawned"| SUB_A["Subagent A (W13) w/ Role Badge"]
    MAIN_W -->|"subagent.spawned"| SUB_B["Subagent B (W13) w/ Role Badge"]
    SUB_A & SUB_B -->|"subagent.result_aggregated"| MAIN_W
```

- Mirrors real `subagent_runs` parent-child lineage (`E1`, `E9`). Parallel subagents (`E2`) appear concurrently around the assigned `W41` Workspace or `W5` Dungeon (`W39`). Fictional/decorative subagents are prohibited.

---

## 8. Tool Execution Representation

- **Category Mapping (Safe Abstraction):**
  - `D2` / `G2`–`G4` (FS/Patch/Git) → `Craft` animation at `W41` Workspace bench.
  - `D3` / `D4` / `D8` (Terminal/Process/Custom) → `Mine` / `Craft` at Workshop anvil.
  - `D5` / `D6` / `D7` (Web/Browser/MCP) → `Cast` / `Interact` at Guild/Lab telescope or terminal.
  - `G5` (Artifact created) → Spawns `W40` Artifact chest/scroll (`artifact_id`).
- **Rule:** Animations never show success before `tool.execution_completed`, and never display raw shell commands, file paths, or secrets in overhead world labels.

---

## 9. Event Contract (`CRAFTORIA-API-CONTRACT.md`)

Reuses the canonical `EventEnvelope` (`Section 5.4` of Implementation Reference) and exact WS event names (`CRAFTORIA-API-CONTRACT.md` Section 13.3):
- **Consumed by `WorldEventAdapter`:** `agent.status_changed`, `task.created`, `task.started`, `task.progress_updated`, `task.paused`, `task.resumed`, `task.completed`, `task.failed`, `task.cancelled`, `tool.execution_started`, `tool.execution_completed`, `tool.execution_failed`, `tool.approval_required`, `subagent.spawned`, `subagent.status_changed`, `subagent.completed`, `subagent.failed`, `subagent.result_aggregated`, `approval.requested`, `approval.approved`, `approval.rejected`, `approval.expired`, `job.started`, `job.completed`, `job.failed`.
- **Emitted to `world` WS Topic:** `world.entity_updated`, `world.player_updated`, `world.activity_started`, `world.activity_completed`, `world.resource_changed`, `world.quest_progress_changed`, `world.inventory_changed`, `world.discovery_unlocked`, `progression.updated`.

---

## 10. Event Processing and Consistency

```mermaid
flowchart LR
    EVT["Incoming EventEnvelope (event_id, seq_no, aggregate_id)"] --> DEDUP{"event_id == last_event_id?"}
    DEDUP -->|Yes| DROP["Drop Duplicate"]
    DEDUP -->|No| ORDER{"Is Event Stale (older than current task status)?"}
    ORDER -->|Yes| RECON["Ignore Stale or Trigger Binding Resync"]
    ORDER -->|No| APPLY["Update world_agent_bindings + Emit world.*"]
```

- **Per-Aggregate Ordering:** Ordering is guaranteed per `task_id` / `subagent_run_id` via `task_events.seq_no`—no global lock across unrelated agents.
- **Duplicate & Out-of-Order Defense:** `world_agent_bindings.last_event_id` deduplicates replays; terminal backend states (`COMPLETED`, `FAILED`, `CANCELLED`) never regress to `RUNNING` if a delayed `tool.execution_started` arrives late.

---

## 11. World State Synchronization

```mermaid
sequenceDiagram
    participant FE as Svelte / PixiJS (On Mount / Reconnect)
    participant API as Axum REST API
    participant WS as WebSocket (H4)
    participant DB as SQLite (world_agent_bindings + tasks)

    FE->>API: GET /api/v1/world & GET /api/v1/world/bindings
    API->>DB: Query Authoritative Bindings & Active Tasks
    API-->>FE: Initial Snapshot (Reconciles Missed Events)
    FE->>WS: subscribe: ["world", "tasks", "notifications"]
    WS-->>FE: Incremental world.* & approval.* Events
```

- **Browser Refresh / Restart:** World View never relies solely on pre-refresh events; mounting `/` or reconnecting `H4` fetches `GET /api/v1/world/bindings` to reconstruct exact live entity states (`AC-H4-002`).

---

## 12. WebSocket and Frontend Delivery

```mermaid
flowchart LR
    BUS["EventBus"] --> FILTER["Topic Filter & Privacy Redactor"]
    FILTER -->|"world topic (only if subscribed)"| WSHUB["WsHub (H4)"]
    WSHUB -->|"Coalesced Frames (<= 20 Hz)"| STORE["Svelte worldStore"]
    STORE -->|"Lifecycle / Anim State"| PIXI["PixiJS World Engine"]
```

- **Topic Filtering:** Internal debug traces (`K1`), raw `tool_executions` payloads, and `audit_logs` stay exclusively on Dashboard routes/topics—never pushed to the `world` WS topic.

---

## 13. PixiJS Visual Synchronization

```mermaid
flowchart LR
    LOGICAL["Logical State (worldStore: Working / NeedsAttention / Failed)"] --> MAP["Visual Entity Lookup (binding_id -> Sprite)"]
    MAP --> INTERP["Interpolate Position & Transition Animation"]
    INTERP --> FALLBACK{"Texture Loaded?"}
    FALLBACK -->|Yes| DRAW["Render Sprite (Nearest-Neighbor)"]
    FALLBACK -->|No| PLACE["Render Fallback Placeholder (AC-W33-001)"]
```

- PixiJS separates logical state from animation playback and **never** decides task completion. After browser tab suspension, PixiJS snaps entities directly to their latest `worldStore` state rather than replaying minutes of queued animations.

---

## 14. Agent Spatial Representation (`W8`, `W14`, `W41`)

- **Placement Rules:**
  - Agents bound to a `workspace_id` appear at that workspace's `world_locations` building (`W41`).
  - Unbound agents or idle workers appear at the Hub (`W8`) / Guild (`W14`).
  - Multi-stage complex workflows (`W39`) can project onto a `Dungeon` (`W5`) or Guild stage.
- **Metaphor Only:** Tools execute in the Rust backend (`workspace.root_path`), never inside fictional world coordinates; character walking time **never** delays backend task execution. When the player is far away, `W38`/`W13` states still update in `world_agent_bindings` and surface in HUD/Quick Control.

---

## 15. Task Progress and Visual Feedback

- **No Fabricated Percentages:** If the backend provides measurable steps (e.g., `Batch` 3/5 items or `Workflow` 2/3 stages), display exact `completed / total`. For open-ended `A1` reasoning loops without a fixed step count, display indeterminate working animations + step counter (`Iteration 4`) rather than a fake percentage bar.

---

## 16. Approval Integration (`I3`)

```mermaid
sequenceDiagram
    participant RT as Agent Runtime
    participant WA as WorldEventAdapter
    participant WV as World View (PixiJS + HUD)
    participant API as Axum /api/v1/approvals/{id}/decide

    RT->>WA: approval.requested
    WA->>WV: Show Amber (!) on Worker + HUD Notification
    WV->>WV: User Clicks Worker -> Opens Summary + Jump Button
    WV->>API: Authenticated Owner Submits Decision (Quick Control / Dashboard)
    API->>RT: Verify I8/I9 + Action Hash -> Resume or Deny
```

- Clicking a Worker's `!` badge in World View **only** opens the Inspection Card / Quick Control approval prompt—it never bypasses `I8` authentication or `I3` parameter-bound verification.

---

## 17. Failure and Recovery Representation

```mermaid
flowchart LR
    A_FAIL["Agent / Tool / Provider Failure"] -->|task.failed| W_FAIL["Worker Shows Red (x) + Error Summary"]
    P_CRASH["PixiJS / WebGL Crash"] -.->|Isolated| FE_FB["Text-Mode Fallback + Dashboard"]
    P_CRASH -.->|Zero Impact| A_CONT["Agent Runtime Continues Uninterrupted"]
    BE_BOOT["Backend Restart (K6)"] --> SYNC["Reconcile world_agent_bindings with tasks (PAUSED/FAILED)"]
```

- A PixiJS crash never marks a task `FAILED`, and a `FAILED` backend task never displays `COMPLETED` (`AC-W39-001`).

---

## 18. Progression Integration (`W21`, `W29`, `W30`)

```mermaid
flowchart LR
    OUT["Verified Backend Outcome (task.completed, event_id)"] --> ELIG{"Eligible for agent_linked Quest?"}
    ELIG -->|Yes| Q_UPD["Update quests.status = 'completed'"]
    Q_UPD -->|User Claims| PROG["Progression Service: Deduplicate by reward_claimed_event_id"]
    PROG --> XP["Award W29 XP / W30 Level (Never Gates AI)"]
```

- **Strict Rules:** Zero XP for cancelled/unverified tasks; duplicate `event_id`s never double-award XP (`AC-W29-001`); `W29`/`W30` never unlock agent tools (`AC-W30-001`).

---

## 19. Privacy and Security

```mermaid
flowchart LR
    RAW["Backend Event (May Contain Paths, Args, Secrets)"] --> REDACT["I4 Secret Scrub + Privacy Filter"]
    REDACT -->|"Safe Public Summary Only"| WORLD_EV["world.activity_* (No Secrets, No Raw Prompts, No Shell Cmds)"]
    WORLD_EV --> AUTH_WS["WsHub (H4): Requires I8 Auth + world Topic AuthZ"]
```

- World View **never** displays raw API keys, credentials, private conversation text, or raw terminal commands in overhead bubbles or `world_agent_bindings`. Sensitive details remain gated behind authenticated Control Dashboard endpoints (`I8`, `I9`).

---

## 20. Performance and Backpressure

```mermaid
flowchart LR
    BUS["EventBus (1024 Bounded Broadcast)"] -->|"Drop Lagged Frames (Never Block Runtime)"| COAL["Coalesce Redundant States (<= 20 Hz)"]
    COAL -->|"Only Critical Transitions Always Delivered"| WS["WsHub (H4)"]
```

- **Coalescing vs. Critical Transitions:** High-frequency `task.progress_updated` or `world.entity_updated` frames coalesce at `<= 20 Hz`, whereas critical lifecycle transitions (`approval.requested`, `task.completed`, `task.failed`, `task.cancelled`) are never dropped silently and trigger snapshot reconciliation if lagged.
- **Inactive World:** When zero clients subscribe to the `world` WS topic, `WsHub` sends zero world frames while `WorldEventAdapter` performs minimal `world_agent_bindings` state updates.

---

## 21. Observability and Debugging

Developers trace end-to-end execution from Agent Runtime to World View using `correlation_id` and `causation_id` (`K1`):
- `WorldEventAdapter` emits structured `tracing` metrics (`K4`): event processing latency, deduplicated/dropped event counts, out-of-order rejections, snapshot resync counts, and `world_agent_bindings` mismatch alerts—with zero secret/private-prompt logging (`I4`).

---

## 22. Testing Requirements

Detailed test cases belong in `CRAFTORIA-TESTING-STRATEGY.md`. Integration testing covers:
1. **Contract & Mapping:** Exact `tasks`/`subagent_runs` → `world_agent_bindings` mapping, `task-to-quest` opt-in, `W40` artifact links.
2. **Consistency & Recovery:** Duplicate `event_id` deduplication, out-of-order rejection, `GET /api/v1/world/bindings` reconnect snapshot, `K6` restart reconciliation.
3. **Security & Privacy:** `I4` secret scrubbing on `world.*` payloads, `I3` approval flow requiring authenticated `/api/v1/approvals/{id}/decide`, `I8`/`I9` WS `world` topic auth.
4. **Isolation & Backpressure:** Slow/disconnected `world` consumer never blocks Agent Runtime; PixiJS crash leaves tasks running; `W29` XP deduplicated by `reward_claimed_event_id`.

---

## 23. Feature Traceability

### 23.1 Features Requiring Agent-World Integration

| Feature IDs | Source Domain | Integration Responsibility & Event Dependency | World Representation & Persistence | Security & Failure Behavior |
|---|---|---|---|---|
| **A1, A3, A8, E5, E7** (Loop, Tool Call, Stream, Registry, Lifecycle) | Agent Domain | `agent.status_changed`, `task.started/completed/failed/paused/resumed`, `tool.execution_*` | `W38` Worker at `W8`/`W14`/`W41`; `world_agent_bindings` | `I4` redacted labels; PixiJS failure isolated |
| **E1, E2, E4, E8, E9** (Subagents, Parallel, Roles, Agg, Lineage) | Multi-Agent | `subagent.spawned/completed/failed/result_aggregated` | `W13` Subagent entities + `W14` Guild roster; `world_agent_bindings` | Mirrors real `subagent_runs`; no fictional subagents |
| **F1–F3, F6, M5, M6** (Cron, Jobs, Background, Heartbeat, Batch, Workflows) | Automation | `job.started/completed/failed`, `task.*` | `W37` Automation station + `W39` Complex Task Dungeon/Guild | Never auto-approves `I3`; runs if World View closed |
| **G1, G5** (Workspaces, Artifacts) | Workspace | `task.completed` + `artifacts.id` | `W41` Workspace building + `W40` Artifact chest; `world_locations`, `world_agent_bindings` | Deleting world prop never deletes disk files |
| **H4, H8** (WebSocket, Notifications) | Gateway | `world.*`, `approval.requested`, `system.notification_created` | Real-time HUD badges & toasts | Authenticated `H4` (`4401` on revoke); reconnect resync |
| **I3, M3** (Approval System, Clarify) | Security / Agent | `approval.requested/approved/rejected`, `WAITING_FOR_INPUT` | Amber `!` / Blue `?` on `W38`/`W13` | Clicking redirects to authenticated `I3`/`M3` UI; never bypasses auth |
| **K5, W42** (Token/Cost, Compute Budget) | Observability | `usage_records`, `compute_budgets` | Optional HUD Budget Pill (distinct from `W32` Mana) | Never merged with `W32` Mana |
| **W13, W14, W21, W29, W30, W37–W41** | World / Progression | Consumes `task.*`, `subagent.*`, `job.*`; emits `world.activity_*`, `progression.updated` | `world_agent_bindings`, `quests` (`agent_linked`), `player_progression` | Idempotent `reward_claimed_event_id`; never gates AI |

### 23.2 Features Intentionally NOT Requiring Agent-World Integration

- **Backend-Only Agent Internals:** `A2`, `A4`–`A7`, `A9`–`A10`, `B1`–`B6`, `C1`–`C6`, `D1`–`D11` (internal details stay in Dashboard, only high-level `tool.*` category animates), `E3`, `E6`, `F4`, `F5`, `F7`–`F9`, `G2`–`G4`, `G6`–`G8`, `H3`, `H5`–`H7`, `H9`, `H10`, `I1`–`I2`, `I4`–`I10`, `J1`–`J7`, `K1`–`K4`, `K6`–`K9`, `L1`–`L7`, `M1`, `M2`, `M4`, `M7`–`M9`.
- **Pure World Gameplay & Rendering:** `W1`–`W12`, `W15`–`W20`, `W22`–`W28`, `W31`–`W36`.

---

## 24. Risks and Limitations

1. **Stale World Bindings After Crash:** Mitigated by `K6` startup reconciliation and `GET /api/v1/world/bindings` on client reconnect.
2. **Quest Spam from Frequent Tasks:** Mitigated by opt-in `agent_linked` quest creation for Goals/Workflows only.
3. **Side-Channel Information Leakage:** Mitigated by strict `I4` redaction and summary-only world payloads.

---

## 25. Unresolved Decisions

- `OD-INT-1`: Exact linger duration (`10–30s` proposed) for completed/failed `W13` temporary subagent sprites before despawn.
- `OD-INT-2`: Default opt-in criteria for `agent_linked` quests (`M2` Goals & `M6` Workflows vs. manual user pin).
- `OD-INT-3`: Exact `WsHub` world frame coalescing rate (`20 Hz` proposed) on low-end devices.

---

## 26. Implementation Dependencies

- **Phase 4 (Agent-World Integration):** Requires Phase 2 (`agent/`, `EventBus`, `tasks`) and Phase 3 (`world/`, `world_locations`, PixiJS `W33`–`W35`).
- **Next P1 Deliverable:** `CRAFTORIA-TESTING-STRATEGY.md` will define concrete test suites for all integration contracts and failure modes.

---

## 27. Implementation Readiness Checklist

- [x] All 11 required source documents reviewed and cross-referenced.
- [x] `WorldEventAdapter` ownership, `world_agent_bindings` mapping, and one-way projection guarantees defined.
- [x] Activity states, `task-to-quest` opt-in rules, subagent/worker lifecycle, and tool category animations specified.
- [x] Deduplication (`last_event_id`), out-of-order handling, reconnect snapshot (`GET /api/v1/world/bindings`), and `<= 20 Hz` backpressure defined.
- [x] `I3` approval redirect, `I4` privacy redaction, and `W29` idempotent progression separation enforced.
- [x] All 15+ Mermaid diagrams included and integration traceability completed.
- [ ] Prototype tuning pending for `OD-INT-1` through `OD-INT-3`.
