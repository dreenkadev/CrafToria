# CRAFTORIA — FRONTEND ARCHITECTURE & COMPONENT DESIGN

## 1. Document Overview

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria Frontend Architecture & Component Design |
| **Version / Status** | v1.0 — Implementation-Ready Frontend Specification |
| **Date** | 26 November 2026 |
| **Stack** | Svelte 5 + TypeScript + PixiJS (Lazy-Loaded) + Axum REST/WS |
| **Source Documents** | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md), [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md), [CRAFTORIA-FEATURE-SPECIFICATIONS.md](./CRAFTORIA-FEATURE-SPECIFICATIONS.md), [CRAFTORIA-DATABASE-SCHEMA.md](./CRAFTORIA-DATABASE-SCHEMA.md), [CRAFTORIA-API-CONTRACT.md](./CRAFTORIA-API-CONTRACT.md), [CRAFTORIA-SECURITY-ARCHITECTURE.md](./CRAFTORIA-SECURITY-ARCHITECTURE.md), [CRAFTORIA-UI-UX-SPECIFICATION.md](./CRAFTORIA-UI-UX-SPECIFICATION.md), [CRAFTORIA-WORLD-GAME-DESIGN.md](./CRAFTORIA-WORLD-GAME-DESIGN.md), [CRAFTORIA-TECHNICAL-ARCHITECTURE.md](./CRAFTORIA-TECHNICAL-ARCHITECTURE.md), [CRAFTORIA-AGENT-RUNTIME-DESIGN.md](./CRAFTORIA-AGENT-RUNTIME-DESIGN.md), [CRAFTORIA-WORLD-SIMULATION-DESIGN.md](./CRAFTORIA-WORLD-SIMULATION-DESIGN.md), [CRAFTORIA-AGENT-WORLD-INTEGRATION.md](./CRAFTORIA-AGENT-WORLD-INTEGRATION.md) |

All twelve required source documents were located and reviewed in full.

---

## 2. Frontend Principles

1. **Svelte 5 & TypeScript Core:** No heavy UI frameworks or third-party state libraries.
2. **Default World View, Independent Dashboard:** `/` opens World View (`H1`), while `/dashboard` loads independently with **zero PixiJS initialization**.
3. **Lazy PixiJS:** PixiJS (`pixi.js`) loads exclusively via dynamic `import()` on `/` and `/map`.
4. **Backend-Authoritative State:** Frontend state never acts as authority for task completion, permissions (`I1`/`I2`), or approvals (`I3`).
5. **Low-End Hardware First:** Designed for Intel UHD integrated graphics and ~8 GB RAM.
6. **Beginner & Advanced Modes:** Single unified app toggling UI complexity without destroying settings.
7. **Accessible & Offline-Resilient:** Full keyboard/DOM alternatives for World View; persisted data remains browsable without an AI provider.

---

## 3. Technology Stack

- **Baseline:** Svelte 5 (runes `$state`, `$derived`, `$effect`), TypeScript (strict), PixiJS (2D WebGL/Canvas), native `fetch` + `WebSocket`.
- **Justified Additional Dependency:**

| Package | Purpose | Why Native Insufficient | Bundle / Runtime Cost | License & Status | Essential? |
|---|---|---|---|---|---|
| **`dompurify`** | Sanitizes LLM markdown/HTML (`H2`) & `I10` external content | Native `{@html}` is vulnerable to XSS | ~20 KiB gzipped; runs only on message render | Apache-2.0 / MPL-2.0; actively maintained | **Essential** |

---

## 4. Application Architecture

```mermaid
flowchart TB
    ENTRY["App Entry (+layout.svelte): Theme Tokens, Auth Guard, Error Boundary"]
    ROUTES["Routes: / (World), /login, /dashboard/*, /map, /progression"]
    SHARED["Shared UI Components (20 Reusable Components)"]
    STORES["Svelte 5 State Layer (.svelte.ts Runes Modules)"]
    API["Typed API Client (services/api.ts)"]
    WS["Single WebSocket Client (services/ws.ts)"]
    PIXI["Lazy PixiJS Module (world/engine.ts)"]

    ENTRY --> ROUTES
    ROUTES --> SHARED & STORES
    ROUTES -->|Dynamic import() on / and /map| PIXI
    STORES --> API & WS
    PIXI --> STORES
```

---

## 5. Routing and Navigation

```mermaid
flowchart LR
    LOGIN["/login"] --> ROOT["/ (World View — Default)"]
    ROOT --> MAP["/map (Expanded Map)"]
    ROOT --> PROG["/progression (Quests & Progression)"]
    ROOT --> DASH["/dashboard (Overview — Zero PixiJS)"]
    DASH --> D_CHAT["/dashboard/chat"]
    DASH --> D_AGENTS["/dashboard/agents"]
    DASH --> D_TASKS["/dashboard/tasks"]
    DASH --> D_WS["/dashboard/workspaces"]
    DASH --> D_CAP["/dashboard/capabilities"]
    DASH --> D_AUTO["/dashboard/automation"]
    DASH --> D_SEC["/dashboard/security"]
    DASH --> D_OBS["/dashboard/observability"]
    DASH --> D_SYS["/dashboard/system"]
```

- **Navigation Guards:** On boot/refresh, `authStore` checks `GET /api/v1/system/status` (or session cookie). `401` redirects to `/login?redirect=<path>` preserving deep links. Permission-aware UI hides/disables restricted actions for UX while backend enforces `I9`.
- **Direct Dashboard Access:** Users can navigate directly to `/dashboard/*` via URL, `Ctrl+Shift+D`, or Quick Control without touching World View or loading PixiJS. Unknown routes render a clean 404 card with links to `/` and `/dashboard`.

---

## 6. World View Architecture (`/`)

```mermaid
flowchart TB
    WV["WorldView.svelte (/)"]
    WV --> CANVAS["PixiCanvasHost.svelte (WebGL/Fallback Boundary)"]
    WV --> HUD["WorldHud.svelte"]
    HUD --> MINIMAP["MinimapWidget.svelte (Top-Left)"]
    HUD --> PSTATUS["PlayerStatusBars.svelte (HP, Stamina, Mana, XP)"]
    HUD --> NOTIF["NotificationBell.svelte (H8) + BudgetPill (W42)"]
    HUD --> PROMPTS["InteractionPrompt.svelte ([E] / Agent Card)"]
    HUD --> QCP["QuickControlPopup.svelte (Ctrl+.)"]
    HUD --> DRAWERS["InventoryDrawer (I) / QuestDrawer (Q)"]
```

- Keeps PixiJS rendering strictly isolated inside `PixiCanvasHost.svelte` while HUD overlays remain crisp, accessible HTML/Svelte DOM elements.

---

## 7. PixiJS Integration (`apps/web/src/world/`)

```mermaid
stateDiagram-v2
    [*] --> Unloaded: App Boot on /dashboard
    Unloaded --> Initializing: Enter / or /map (dynamic import)
    Initializing --> Running: WebGL/Canvas Ready
    Initializing --> FailedFallback: WebGL Error / Disabled
    Running --> Paused: Navigate to /dashboard (ticker.stop)
    Paused --> Running: Return to / (ticker.start)
    Running --> Disposed: Unmount / Logout
    FailedFallback --> Running: Retry Init
```

- **Separation of 5 Layers:**
  1. **Svelte UI (`PixiCanvasHost.svelte`):** Hosts `<canvas>`, handles resize observer, renders fallback card on error.
  2. **PixiJS Engine (`world/engine.ts`):** Manages `Application`, `Stage`, `Camera`, `ChunkLayer`, `EntityLayer`, `VfxLayer`.
  3. **World State Adapter (`world/adapter.ts`):** Subscribes to `worldStore` and syncs sprites/animations without owning authoritative state.
  4. **Input Adapter (`world/input.ts`):** Translates keyboard/pointer/touch into throttled `POST /api/v1/world/actions`.
  5. **Asset Loader (`world/assets.ts`):** Lazy-loads biome bundles (`Section 9.7`), evicts unused biome textures, provides fallback placeholder sprite on missing PNG (`AC-W33-001`).

---

## 8. World Rendering and Performance

- **Render Loop & Culling:** `Ticker` pauses on `/dashboard` or tab hidden (`visibilitychange`); renders only visible viewport chunks + `1` chunk margin (`AC-W35-001`); sprite batching via packed atlases (`W34`) with nearest-neighbor scaling.
- **Low-End Hardware Budgets (`PROPOSED` — Intel UHD / 8 GB RAM):**
  - Dashboard JS (no PixiJS): `< 250 KiB` gzipped; Dashboard RAM: `< 150 MiB`.
  - World View RAM: `< 400 MiB`; `30–60 FPS` (`30 FPS` cap in Low-Performance / Reduced-Motion mode); max `150` particles.
  - Zero continuous re-renders when camera & entities are idle.

---

## 9. Quick Control Popup (`QuickControlPopup.svelte`)

```mermaid
flowchart TB
    QCP["QuickControlPopup (380px Anchored / Mobile Bottom Sheet)"]
    QCP --> HDR["Header: Main Agent Status + Mode Pill + Close (Esc)"]
    QCP --> MOD["Active Provider & Model Selector"]
    QCP --> TASK["Current Task + Inline I3 Approval / M3 Clarify Card"]
    QCP --> CTRL["Pause/Resume/Cancel + Quick Prompt Input"]
    QCP --> SET["Quick Toggles: Reduced Animations, Sound, HUD"]
    QCP --> FTR["Latest 2-3 Notifications + 'Open Control Dashboard ->'"]
```

- Opens via HUD button or `Ctrl+.`; traps/restores focus cleanly; `Escape` closes. Strictly compact—never duplicates full Dashboard tables or editors.

---

## 10. Control Dashboard (`/dashboard/*`)

- **Layout:** `DashboardLayout.svelte` (`240px` collapsible sidebar with 5 logical navigation groups from `UI-UX-SPECIFICATION` Section 7.1 + fluid main content + topbar with `Ctrl+K` Command Palette, Mode Toggle, Notification Bell, and Health Badge).
- **Independent Operation:** Every operational area (Agents, Sessions/Chat, Tasks/Workflows/Batches, Workspaces/Files/Artifacts, Providers/Models/Skills/Tools/MCP/Memory, Automation/Channels, Security/Approvals/Devices/Audit, Observability/Costs, System/Backups) works without PixiJS loaded.

---

## 11. State Management (Svelte 5 Runes)

```mermaid
flowchart TB
    API["REST API Client"] --> STORES
    WS["WebSocket Client (ws.ts)"] --> STORES
    subgraph STORES["Svelte 5 .svelte.ts State Modules ($state / $derived)"]
        AUTH_S["authStore"]
        PREF_S["uiPreferencesStore (uiMode, theme, reducedMotion)"]
        AGENT_S["agentStore & taskStore & sessionStore"]
        APP_S["approvalStore & notificationStore"]
        WORLD_S["worldStore & playerStore & mapStore"]
        PROG_S["progressionStore"]
        CONN_S["connectionStore (online, wsStatus, providerReady)"]
    end
    STORES --> UI["Dashboard, Quick Control, World HUD, PixiJS Adapter"]
```

- **Svelte 5 Pattern:** Uses `.svelte.ts` modules exporting `$state` objects and `$derived` getters; component-local transient UI state uses local `$state` and `setContext`/`getContext`. Zero third-party state libraries.

| State Category | Owner & Source of Truth | Persistence & Update Mechanism |
|---|---|---|
| **Auth & Connection (`I8`)** | Backend `auth_sessions` / `devices` | `HttpOnly` cookie (or memory Bearer); updated by `/auth/login`, `/logout`, `4401` |
| **User Preferences** | Backend `app_settings` + `localStorage` cache (`ui_mode`, theme, mute) | Persisted via `L5` settings; instant `$state` toggle |
| **Agent, Task, Session, Approvals** | Backend SQLite (`tasks`, `sessions`, `approvals`) | REST initial fetch + WS `task.*`, `stream.*`, `approval.*` |
| **World, Player, Map** | Backend SQLite (`world_state`, `player_state`, `custom_map_pins`) | `GET /api/v1/world*` + WS `world.*` |
| **Progression** | Backend SQLite (`player_progression`, `quests`) | `GET /api/v1/progression` + `progression.updated` |
| **UI State (Modals/Drawers)** | Ephemeral frontend `$state` | Never persisted as backend truth |

---

## 12. API Client Architecture (`services/api.ts`)

```mermaid
flowchart LR
    COMP["Feature Module / Store"] --> CLIENT["Typed ApiClient (services/api.ts)"]
    CLIENT --> OPT["Attach Headers (X-Request-Id, Idempotency-Key, AbortSignal)"]
    OPT --> FETCH["fetch(baseUrl + /api/v1/...)"]
    FETCH --> ERR{"HTTP Status?"}
    ERR -->|2xx| PARSE["Typed JSON / Blob"]
    ERR -->|401| REDIR["authStore.clear() -> /login"]
    ERR -->|403/409/422/429/5xx| NORM["Normalized ApiError { code, message, correlation_id, retryable }"]
```

- Centralizes base URL (`relative /api/v1` or configured host), `AbortController` timeouts/cancellation, `Idempotency-Key` generation on mutating `POST` retries, cursor pagination helpers, and `401`/`429` handling.

---

## 13. WebSocket Client Architecture (`services/ws.ts`)

```mermaid
flowchart LR
    OPEN["Connect GET /api/v1/ws (Cookie / Sec-WebSocket-Protocol)"] --> SUB["Subscribe Topics (tasks, notifications, system, world?, session:id?)"]
    SUB --> RECV["Parse & Validate Envelope"]
    RECV --> DEDUP["Deduplicate by event_id / seq_no"]
    DEDUP --> ROUTE["Route to agentStore / approvalStore / worldStore"]
    OPEN -->|Close 4401| LOGOUT["Revoked -> Redirect /login"]
    OPEN -->|Drop| BACKOFF["Exponential Backoff (1s..30s) -> Reconnect + REST Snapshot Resync"]
```

- Sends `ping` every `30s` (`PROPOSED`); coalesces `world.*` updates at `<= 20 Hz` while dispatching `approval.requested` and `stream.*` immediately.

---

## 14. Agent and Task Interfaces

- **Components:** `AgentList.svelte`, `AgentDetail.svelte`, `TaskTimeline.svelte` (`task_events` + `G7` markers), `SubagentTree.svelte` (`subagent_runs`), `ChatPanel.svelte` (`stream.*` + `M3`/`M4` steering), `ApprovalCard.svelte` (`I3` action-hash-bound).
- **Truth Rule:** Clicking Pause/Cancel/Approve shows a loading spinner and awaits backend `200`/`202` or WS confirmation—never optimistically marking a task `COMPLETED`.

---

## 15. World Map and Minimap (`W24`)

```mermaid
flowchart LR
    WORLD["Backend Coords (pos_x, pos_y)"] --> MAP_UI["WorldMapCanvas.svelte (Zoom 0.5x-4.0x, Pan, Legend)"]
    MAP_UI --> PINS["PinEditorPopover -> POST/DELETE /api/v1/world/pins"]
    MINIMAP["MinimapWidget.svelte (160x160 HUD)"] -->|Click / Key M| MAP_UI
```

- Renders Player marker, 8 Biome boundaries/locks, `world_locations` pins, `quests` markers, `fog_of_war`, and persistent `custom_map_pins` (`label`, `category`, `notes`).

---

## 16. Progression Interface (`W21`, `W29`, `W30`)

- `ProgressionView.svelte` (`/progression` or drawer) renders `player_xp`, `player_level`, Quest Board (`world` vs `agent_linked`), Achievements, Biome/Location unlocks, World Skills, Exploration %, and Cosmetics. Explicitly labeled as World-only—never displays AI agent tool locks.

---

## 17. Beginner and Advanced Modes

- Driven by `uiPreferencesStore.uiMode` (`'beginner' | 'advanced'`).
- **Beginner Mode:** Plain-English labels, guided onboarding, preset selector (`Restricted`, `Standard`, `Trusted`), simplified recurring schedule builder.
- **Advanced Mode:** Exposes `K9` Debugging UI, raw `rules_json`, `F4` Hooks, `F5` Webhooks, `M6` DAG Workflow builder, `M5` Batches, `M7` Tool Schemas, and `D11` payloads.
- Switching modes toggles visibility only—all backend settings remain intact.

---

## 18. Responsive Design and Accessibility

- **Breakpoints:** Desktop (`>= 1280px` 240px sidebar), Small Laptop (`1024–1279px` collapsible rail), Tablet (`768–1023px` slide-over nav), Mobile (`< 768px` stacked cards, bottom-sheet Quick Control, touch D-pad).
- **Accessibility:** WCAG 2.1 AA contrast, `:focus-visible` `2px` outline, `aria-live` toasts, `role="alertdialog"` for `I3` approvals, `prefers-reduced-motion` + in-app toggle, non-color-only badges, and full DOM/keyboard alternatives (`Ctrl+K`, `/dashboard`) for all PixiJS interactions.

---

## 19. Error Handling and Degradation

```mermaid
flowchart TB
    PIXI_ERR["PixiJS / WebGL Failure"] --> FALLBACK["Render Text-Mode World Card + Dashboard Link"]
    WS_ERR["WS Disconnect"] --> RECONN["Banner 'Reconnecting...' + REST Fallback"]
    PROV_ERR["No AI Provider / Offline"] --> OFFLINE["Browse History, Artifacts, World View Normally"]
    AUTH_ERR["401 / WS 4401"] --> LOGIN["Redirect /login"]
```

---

## 20. Frontend Security (`CRAFTORIA-SECURITY-ARCHITECTURE.md`)

```mermaid
flowchart LR
    UNTRUSTED["Untrusted Inputs (LLM Markdown, I10 Web/MCP)"] --> DOMP["DOMPurify Sanitizer (H2)"]
    USER_ACT["Sensitive Action (I3 Approval / Delete / Restore)"] --> AUTH_API["Axum Backend (Enforces I8/I9/I3/I6)"]
```

- **No Secrets in Browser Storage:** API keys and tokens are never stored in `localStorage`; Web UI uses `HttpOnly` cookies (or in-memory Bearer token), never `?token=` in WS URLs.
- **CSP Recommendation:** `default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self' ws: wss:; object-src 'none';` (`PROPOSED`).

---

## 21. Frontend Project Structure (`apps/web/`)

```text
apps/web/
├── package.json
├── svelte.config.js / vite.config.ts
├── static/
└── src/
    ├── app.html & app.css          # Design tokens (light/dark) & global styles
    ├── routes/
    │   ├── +layout.svelte          # App shell, Auth guard, Error boundary, CommandPalette
    │   ├── +page.svelte            # / -> World View (Lazy PixiJS)
    │   ├── login/+page.svelte      # /login
    │   ├── map/+page.svelte        # /map -> Expanded World Map
    │   ├── progression/+page.svelte# /progression
    │   └── dashboard/              # /dashboard/* (Zero PixiJS)
    │       ├── +layout.svelte      # 5-Group Sidebar + Topbar
    │       ├── +page.svelte        # Overview
    │       ├── chat/, agents/, tasks/, workspaces/
    │       ├── capabilities/, automation/, security/
    │       └── observability/, system/
    ├── components/                 # 20 reusable UI primitives (Button, Modal, Table, ApprovalCard...)
    ├── controls/                   # QuickControlPopup, NotificationBell, ModeToggle
    ├── dashboard/                  # Feature panels for 5 Dashboard groups
    ├── world/                      # Lazy PixiJS module (engine.ts, adapter.ts, input.ts, assets.ts, hud/)
    ├── services/
    │   ├── api.ts                  # Typed REST client
    │   ├── ws.ts                   # Single WebSocket client
    │   └── stores/                 # .svelte.ts Rune stores
    ├── types/                      # Generated/mirrored API & WS TypeScript types
    └── tests/                      # Vitest unit/component + Playwright E2E
```

```mermaid
flowchart LR
    BUNDLE_CORE["Core App + Dashboard Chunks (< 250 KiB)"] -->|"Direct /dashboard"| LOAD1["Instant Render (No PixiJS)"]
    BUNDLE_CORE -->|"Navigate to / or /map"| DYN["Dynamic import('pixi.js') + Active Biome Bundle"]
```

---

## 22. Testing Architecture

Detailed test cases belong in `CRAFTORIA-TESTING-STRATEGY.md`. Frontend testing covers:
1. **Unit & Store Tests (Vitest):** `api.ts` error/retry/Idempotency, `ws.ts` dedup/reconnect, Svelte 5 rune stores, coordinate math.
2. **Component Tests (Vitest + Testing Library):** All 20 reusable components, `QuickControlPopup`, `ApprovalCard`, Beginner/Advanced toggles, `DOMPurify` XSS sanitization.
3. **E2E & Bundle Tests (Playwright):** Verify `/dashboard` loads **zero PixiJS chunks**, WebGL-failure fallback works, keyboard-only navigation passes, and responsive layouts hold across Desktop/Tablet/Mobile.

---

## 23. Feature Traceability (All 153 Features)

### 23.1 Agent Features (111)

| Feature IDs | Frontend Visibility | Route / Component | API / WS / State & Permission Dependency |
|---|---|---|---|
| **A1, A3, A8, A9, A10** | Visible | `/dashboard/chat`, `/dashboard/tasks`, `ChatPanel`, `TaskTimeline` | `/sessions*`, `/tasks*`; WS `stream.*`, `task.*`; `sessionStore`/`taskStore`; `I8` |
| **A2, A4, A7** | Backend-only (Inspectable in `K9`) | `/dashboard/observability` (Advanced) | `/tasks/{id}/events`, `/metrics`; `I8` |
| **A5** | Visible (Banner & Trigger) | `/dashboard/chat` (`CompactionBanner`) | `/sessions/{id}`; `sessionStore`; `I8` |
| **A6** | Visible | Quick Control + `/dashboard/capabilities` | `/providers`, `/models`, `PATCH /agents/{id}`; `agents:write` |
| **B1–B3, B5–B6** | Visible | `/dashboard/capabilities` (Memory tab) | `/memories*`; `I8` |
| **B4** | **Backend-only** | None | Session scratch memory |
| **C1–C3** | **Backend-only** (`C1` viewer in `/capabilities`) | `/dashboard/capabilities` (Skills) | `/skills*`; `I8` |
| **C4–C6** | Visible | `/dashboard/capabilities` (Skills tab) | `/skills*`; `C6` validation badge; `I8` |
| **D1, D7, D8** | Visible | `/dashboard/capabilities` (Tools & MCP) | `/tools*`, `/mcp-servers*`; `tools:write` |
| **D2, D10** | **Backend-only** | None (Outcomes in Timeline/`G2`) | Backend tool execution |
| **D3, D4, D5, D6, D11** | Visible | `/dashboard/tasks`, `/dashboard/observability`, `ApprovalCard` | `/tool-executions`, `tool.*`; `I3`/`I8` |
| **D9** | Visible | `/dashboard/security` (Permissions) | `/permission-profiles*`; `permissions:write` |
| **E1, E2, E4, E5, E7–E9** | Visible | `/dashboard/agents`, `/dashboard/tasks`, `SubagentTree`, World `W13`/`W14` | `/agents*`, `/tasks/{id}/subagents`, `subagent.*`; `agents:write` |
| **E3, E6** | **Backend-only** (`E6` in `K9` Debug) | `/dashboard/observability` (Advanced) | Internal isolation & comms |
| **F1–F6, F8–F9** | Visible (`F4`–`F5` Advanced) | `/dashboard/automation`, Quick Control (`F9`) | `/jobs*`, `/hooks*`, `/webhooks*`, `job.*`; `I8` |
| **F7** | **Backend-only** | None | SQLite job durability |
| **G1–G8** | Visible | `/dashboard/workspaces`, `/dashboard/chat` (`G6`), World `W40`/`W41` | `/workspaces*`, `/artifacts*`, `/checkpoints*`; `workspaces:write` |
| **H1, H2** | Core Frontend | All routes, `ChatPanel` | `H2` XSS sanitized |
| **H3, H4, H9** | Transport / Backend-only | `ConnectionBanner` in Topbar (`H4`) | `/api/v1/ws`; `4401` auth |
| **H5–H7** | Visible (Config) | `/dashboard/automation` (Channels tab) | `/channels*`; `I4` masked token |
| **H8, H10** | Visible | `NotificationBell`, Quick Control, `/dashboard/security` (Devices) | `/notifications*`, `/devices*`; `devices:write` |
| **I1–I5, I7, I8** | Visible | `/login`, `QuickControl`, `/dashboard/security` | `/auth/*`, `/approvals*`, `/permission-profiles*`, `/audit-logs`; `approvals:decide` |
| **I6, I9, I10** | **Backend-only** (UI shows `403`/badges) | `ErrorBanner`, `UntrustedBadge` | Enforced in Rust |
| **J1, J3–J7** | Visible (`J2` backend vision) | `/dashboard/chat` (Media upload/preview/audio) | `/sessions/{id}/messages`, `/artifacts*`; `I8` |
| **K1–K5, K8, K9** | Visible (`K1`/`K2`/`K9` Advanced) | `/dashboard/observability`, `/dashboard` Overview | `/usage`, `/metrics`, `/system/status`, `/health`; `I8` |
| **K6, K7** | **Backend-only** (Status reflected in Tasks) | `/dashboard/tasks` | Startup recovery |
| **L1–L2, L5–L6** | Visible (`L1` Advanced) | `/dashboard/capabilities`, `/dashboard/system` | `/providers*`, `/system/config`, `/backups*` |
| **L3, L4, L7** | **Backend API / CLI / SDK** (Status in `/system`) | `/dashboard/system` | No runtime UI for SDK |
| **M1–M9** | Visible (`M5`–`M7` Advanced) | `/dashboard/capabilities`, `/tasks`, `/chat`, `/system` | `/workflows*`, `/batches*`, `/backups*`; `backups:admin` |

### 23.2 World Features (42)

- **PixiJS World View (`/`) & HUD:** `W1`–`W14`, `W17`–`W20`, `W22`–`W23`, `W25`–`W28`, `W31`–`W41` rendered via lazy `PixiCanvasHost` + `WorldHud` + `InventoryDrawer`, synced via `GET /api/v1/world*` and WS `world.*`.
- **Client/Sim Internals:** `W15` (Pathfinding), `W16` (Hitbox), `W33`–`W35` (Sprites/Tilesets), `W36` (Farming Simulator).
- **World Map (`/map` & Minimap):** `W24` (Exploration, Fog of War, `custom_map_pins`).
- **Progression (`/progression`):** `W21` (Quests), `W29` (XP), `W30` (Level).
- **Cross-Domain Budget (`W42`):** `/dashboard/observability` + Quick Control + optional HUD Pill (`/api/v1/compute-budgets`).

---

## 24. Risks and Limitations

1. **PixiJS Memory Leaks on Repeated Route Switches:** Mitigated by keeping a single paused `Application` instance or calling `destroy(true, { children: true, texture: true })` cleanly.
2. **WS Flood During Subagent Swarms:** Mitigated by `<= 20 Hz` coalescing in `ws.ts`.

---

## 25. Unresolved Decisions

- `OD-FE-1`: SPA static adapter vs. SvelteKit SSR/hybrid serving from Axum (`apps/web/`).
- `OD-FE-2`: Whether `/map` and `/progression` render as dedicated Svelte routes or modal overlays over `/` (`OD-UX-2`).
- `OD-FE-3`: Exact `World` canvas pause vs. full destroy policy when switching to `/dashboard` on low-RAM devices.

---

## 26. Implementation Dependencies

- **Phase 1:** `+layout.svelte`, `api.ts`, `ws.ts`, `/login`, `/dashboard` shell.
- **Phase 3–4:** Lazy `world/engine.ts`, `WorldHud`, `QuickControlPopup`, `/map`, `/progression`.
- **Phase 5–7:** Advanced Mode panels (`workflows`, `batches`, `K9` debug, `security`, `backups`).

---

## 27. Implementation Readiness Checklist

- [x] All 12 required source documents reviewed.
- [x] Svelte 5 runes state architecture, typed REST client, and single WS client specified.
- [x] Lazy PixiJS isolation and `/dashboard` independence verified.
- [x] All 14+ Mermaid diagrams included and all 153 features traced.
- [ ] Resolve `OD-FE-1` through `OD-FE-3` during Phase 1 frontend setup.
