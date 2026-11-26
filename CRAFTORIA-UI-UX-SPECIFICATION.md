# CRAFTORIA — UI/UX SPECIFICATION

## 1. Document Overview

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria UI/UX Specification |
| **Version / Status** | v1.0 — Implementation-Oriented UI/UX Specification |
| **Date** | 26 November 2026 |
| **Frontend Stack** | Svelte 5, TypeScript, PixiJS (2D World Renderer) |
| **Backend Stack** | Rust Modular Monolith, Axum HTTP API, WebSocket (`GET /api/v1/ws`), SQLite WAL |
| **Source Documents** | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md), [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md), [CRAFTORIA-FEATURE-SPECIFICATIONS.md](./CRAFTORIA-FEATURE-SPECIFICATIONS.md), [CRAFTORIA-DATABASE-SCHEMA.md](./CRAFTORIA-DATABASE-SCHEMA.md), [CRAFTORIA-API-CONTRACT.md](./CRAFTORIA-API-CONTRACT.md), [CRAFTORIA-SECURITY-ARCHITECTURE.md](./CRAFTORIA-SECURITY-ARCHITECTURE.md) |

All six required source documents were located and reviewed in full. Where source documents leave UI details open or contain minor naming discrepancies, those items are explicitly marked `PROPOSED` or `OPEN DECISION` and cataloged in Section 20.

---

## 2. Product UX Principles

Craftoria is an **AI Agent Platform** with an interactive 2D pixel-art world as its primary visual experience—not a game with bolted-on AI. Every UI/UX decision follows eight non-negotiable rules (`CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Sections 1.2, 2.3, 7.5):

1. **Agent-First, World-Powered:** Agent execution and automation are the primary product. The pixel world visualizes real backend activity (`world_agent_bindings`) without owning task truth.
2. **World Never Blocks Work:** Closing World View, failing to load PixiJS, or experiencing player survival penalties (`W31` HP/hunger/temperature/combat) never pauses, cancels, or degrades backend agent tasks.
3. **Direct Dashboard Access:** Users can open the full Control Dashboard directly (e.g., `/dashboard`) without initializing PixiJS or loading heavy world asset bundles.
4. **One-Way Projection:** World animations and simulation outcomes never modify authoritative `tasks`, `approvals`, or `permission_profiles` state.
5. **Strict Domain Separation:** Player XP (`W29`), Level (`W30`), Quests (`W21`), and Mana (`W32`) are never merged with Agent Skills (`C1`–`C6`), Compute Budget (`W42` / `K5`), or Agent Capabilities. Core AI features are never locked behind world progression.
6. **Dual Audience (Beginner & Advanced):** Beginners get guided defaults and plain-English controls; advanced users get full diagnostic, permission, workflow, and runtime controls within the same unified application.
7. **Offline-Resilient Shell:** The UI must open, navigate, and display persisted sessions, tasks, artifacts, and world state even when no AI provider is configured or internet connectivity is unavailable.
8. **Accessible & Text-Inspectable:** Every visual world indicator (agent working, approval needed, artifact dropped) has a plain-text equivalent and keyboard-accessible path.

---

## 3. Information Architecture

Craftoria's Presentation Domain is organized into four primary surfaces backed by shared Authentication (`/login`) and real-time WebSocket (`GET /api/v1/ws`) infrastructure:

```mermaid
flowchart TB
    AUTH["/login (When I8 Auth Required)"] --> ROOT["/ (World View — Default Entry)"]
    ROOT --> HUD["World HUD Overlay (Status, Minimap, Hotkeys)"]
    HUD --> QCP["Quick Control Popup (Compact Agent Controls)"]
    HUD --> MAP["Expanded World Map (/map or Overlay)"]
    HUD --> PROG["Progression & Quests (/progression or Overlay)"]
    HUD --> INV["Inventory & Crafting Drawer"]
    QCP -->|"Open Full Dashboard"| DASH["/dashboard (Control Dashboard — Lazy, No PixiJS)"]
    ROOT -->|"Direct URL / Shortcut"| DASH

    subgraph DASH_NAV["Control Dashboard Navigation (5 Groups)"]
        G1["1. Workspace & Overview"]
        G2["2. Agents & Execution"]
        G3["3. Capabilities & Integrations"]
        G4["4. Security & Governance"]
        G5["5. Observability & System"]
    end

    DASH --> DASH_NAV
```

### Surface Responsibilities (Zero Duplication)

| Surface | Primary Purpose | What Belongs Here | What Does NOT Belong Here |
|---|---|---|---|
| **World View (`/`)** | Ambient spatial visualization of agents, workspaces (`W41`), artifacts (`W40`), and cozy 2D exploration/gameplay. | PixiJS canvas, World HUD, character/NPC/worker interaction, casual gathering/farming/mining/combat, world-to-agent inspection triggers. | Complex forms, JSON schema editors, permission rule builders, multi-tab log tables, provider API key forms. |
| **Quick Control Popup** | Fast, zero-navigation status check and immediate action from World View. | Main agent status, active provider/model, current task summary, Pause/Resume/Cancel, pending approval/clarification quick-jump, Beginner/Advanced toggle, Dashboard link. | Multi-agent graphs, full chat history, skill/tool registries, cost charts, system settings. |
| **Control Dashboard (`/dashboard`)** | Full operational, professional AI Agent Platform management without requiring PixiJS. | All 20 operational management areas (Overview, Agents, Sessions, Chat, Subagents, Providers/Models, Skills, Tools/MCP, Workspaces/Files, Memory, Automation, Workflows, Permissions/Approvals, History, Logs/Observability, Costs, Security, Notifications, System, Backup/Restore). | 2D world rendering, tilemaps, player HP/hunger, crafting recipes. |
| **World Map & Progression** | Spatial navigation (`W24`) and player progression (`W29`–`W30`, `W21`). | Minimap, expanded pan/zoom map, fog of war, custom pins, quest board, achievements, biome unlocks, world skills, cosmetics. | Agent task execution, `K5` token budgets, `C1`–`C6` agent skills. |

---

## 4. Application Navigation

### 4.1 Route Map

| Route | View / Destination | PixiJS Loaded? | Auth Required (`I8`) |
|---|---|---|---|
| `/` | **World View** (Default opening experience) | Yes (lazy on mount) | Per deployment mode (mandatory in Cloud/non-loopback) |
| `/login` | **Authentication Screen** (`POST /api/v1/auth/login`) | No | Public |
| `/dashboard` | **Dashboard Overview** | No | Yes (when `I8` active) |
| `/dashboard/chat` | **Chat & Sessions** (`H2`, `A9`, `A10`) | No | Yes |
| `/dashboard/agents` | **Agents, Roles & Subagents** (`E1`–`E9`) | No | Yes |
| `/dashboard/tasks` | **Tasks, Workflows & Batches** (`D`, `M5`, `M6`) | No | Yes |
| `/dashboard/workspaces` | **Workspaces, Files & Artifacts** (`G1`–`G8`) | No | Yes |
| `/dashboard/capabilities` | **Providers, Models, Skills, Tools, MCP & Memory** | No | Yes |
| `/dashboard/automation` | **Cron Jobs, Hooks, Webhooks & Channels** (`F1`–`F6`, `H5`–`H7`) | No | Yes |
| `/dashboard/security` | **Approvals, Permissions, Secrets, Devices & Audit** (`I1`–`I10`, `H10`) | No | Yes |
| `/dashboard/observability` | **Logs, Traces, Errors, Metrics & Costs** (`K1`–`K9`, `W42`) | No | Yes |
| `/dashboard/system` | **System Settings, Import/Export & Backups** (`L5`, `L6`, `M8`, `M9`) | No | Yes |
| `/map` *(or World Overlay)* | **Expanded World Map** (`W24`, `custom_map_pins`) | Optional / 2D Canvas | Yes |
| `/progression` *(or World Overlay)* | **Progression, Quests & Achievements** (`W21`, `W29`, `W30`) | No | Yes |

### 4.2 Global Keyboard Shortcuts (`PROPOSED`)

| Shortcut | Action | Context |
|---|---|---|
| `Ctrl+K` / `Cmd+K` | Open Command / Quick Switcher Palette (jump to any Dashboard section, Agent, Session, or World View) | Global |
| `Ctrl+.` / `Cmd+.` | Toggle **Quick Control Popup** | World View |
| `Ctrl+Shift+D` | Switch between **World View (`/`)** and **Control Dashboard (`/dashboard`)** | Global |
| `M` | Toggle **Expanded World Map** | World View |
| `I` | Toggle **Inventory & Equipment Drawer** | World View |
| `Q` | Toggle **Quest Board & Progression** | World View |
| `Escape` | Close active modal, drawer, or Quick Control Popup | Global |

---

## 5. World View Specification (`/`)

World View is the default opening screen (`CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 7.1).

### 5.1 Spatial Layout (World HUD + PixiJS Viewport)

```text
+-----------------------------------------------------------------------+
| [Minimap (Top-Left)]          [Biome & Time/Weather]   [Notifications]|
| [Player HP/Stamina/Mana/XP]                            [Alerts Badge] |
|                                                                       |
|                                                                       |
|                     PIXIJS 2D WORLD VIEWPORT                          |
|         (Hub / 8 Biomes / Buildings / Workers / Subagents / NPCs)     |
|                                                                       |
|                                                                       |
| [Active Task Toast / Worker Bubble (non-blocking)]                    |
+-----------------------------------------------------------------------+
| [Inventory] [Map] [Quests] [Progression]   | [Quick Control] [Dash]   |
+-----------------------------------------------------------------------+
```

### 5.2 World View Elements

1. **Main World Viewport (PixiJS):**
   - Renders top-down 2D pixel-art Overworld (`W6`), Hub (`W8`), 8 Biomes (`W1`), Villages (`W2`), Towns (`W3`), Caves (`W4`), Dungeons (`W5`), Secret Areas (`W7`), dynamic lighting/day-night cycle (`W25`), and 7 weather states (`W9`).
   - Uses viewport culling and nearest-neighbor scaling (`W33`–`W35`).
2. **Player Character (`player_state`):**
   - Controlled via WASD/Arrow keys, click-to-move/interact, or mobile touch D-pad.
   - Displays equipped gear (`W27`) and world animations (`Idle`, `Walk`, `Run`, `Gather`, `Mine`, `Farm`, `Craft`, `Cast`, `Combat`).
3. **NPCs & Agent Representations (`W11`, `W13`, `W14`, `W38`):**
   - **NPCs (`W11`):** Villagers, merchants, blacksmiths, guild NPCs with dialogue/quest prompts.
   - **Main Agent / Workers (`W38`) & Subagents (`W13`):** Projected from `world_agent_bindings` at `W41` Workspace stations (Workshop, Lab, Outpost) or `W14` Guild Hall.
   - **Visual Status Indicators:** Subtle pixel-art overhead icons (working gears, amber `!` for `AWAITING_APPROVAL` / `WAITING_FOR_INPUT`, green check for `COMPLETED`, red `×` for `FAILED`). Clicking any worker/subagent opens a compact **Agent Activity Inspection Card** with plain-text task status, correlation ID, and direct jump to Quick Control or Dashboard.
4. **Locations & Buildings (`world_locations`):**
   - `W41` Workspace buildings map 1:1 to backend `workspaces.id` (`world_locations.workspace_id`). `W40` Artifact chests/markers map to `artifacts.id` for preview/download.
   - Deleting a visual prop in World View **never** deletes underlying files or artifacts on disk.
5. **World HUD (`Section 7.4`):**
   - **Top-Left:** Compact Minimap (`W24`), Player Status bars (`W31` HP, Stamina, Hunger/Thirst/Temp, `W32` Mana, `W29` XP & `W30` Level).
   - **Top-Center:** Current Biome name, location, Day count, Time, and Weather icon (`world_state`).
   - **Top-Right:** Notification bell (`H8`) with unread badge count (grouping approval alerts, task completions, and world notices) + Compute Budget pill (`W42` optional HUD indicator, clearly labeled as AI Budget, distinct from Mana).
   - **Bottom Bar:** Quick action shortcuts (`Inventory`, `Map`, `Quests`, `Progression`) on the left; `Quick Control` button (showing live Main Agent status dot) and `Control Dashboard` button on the right.
6. **World Interaction Controls:**
   - Context-sensitive `[E]` / click interaction prompt near gatherable trees/rocks (`W19`), ore veins (`W20`), farm plots (`W17`), crafting stations (`W18`), NPCs (`W11`), artifact chests (`W40`), and sub-area entrances (`W4`, `W5`, `W7`).

---

## 6. Quick Control Popup Specification

Accessible from the World HUD bottom-right button or `Ctrl+.`. **Strictly compact** (max width `380px`, anchored bottom-right above the HUD bar)—never a replacement for `/dashboard`.

### Contents (Strictly Scoped to Frequent Controls)

1. **Header:** Main Agent name + live status badge (`idle` / `running` / `paused` / `awaiting_approval` / `failed`) + Beginner/Advanced mode pill + close (`×`).
2. **Active Provider & Model:** Compact dropdown/selector showing current provider & model (e.g., `Anthropic · claude-sonnet`) with quick switch (`PATCH /api/v1/agents/{id}`).
3. **Current Task Indicator:** Active task title/prompt snippet, progress step, and `W42` budget warning if near cap.
   - If `AWAITING_APPROVAL` (`I3`) or `WAITING_FOR_INPUT` (`M3`): displays inline **Review & Approve / Deny** action or **Reply** input right in the popup.
4. **Execution Controls:** Context-aware **Pause / Resume** (`POST /api/v1/tasks/{id}/pause|resume`) and **Cancel** (`POST /api/v1/tasks/{id}/cancel` with confirmation) + **Quick Prompt** single-line input to send a task to the active session.
5. **Quick Settings:** Toggles for *World Animations (Normal / Reduced)*, *Sound*, and *HUD Density*.
6. **Notifications Preview:** Latest 2–3 unread `H8` notifications with click-to-jump.
7. **Footer Action:** Prominent primary button **"Open Control Dashboard →"** navigating to `/dashboard`.

---

## 7. Control Dashboard Specification (`/dashboard`)

The Control Dashboard is a clean, professional, high-contrast operational interface. It loads **without PixiJS**.

### 7.1 Navigation Architecture (5 Logical Groups)

To avoid a cluttered 20-item sidebar, features are grouped into **5 top-level sidebar categories** with clean secondary tabs inside each route:

| Sidebar Group | Route | Contained Operational Areas & Tabs |
|---|---|---|
| **1. Overview & Chat** | `/dashboard`<br>`/dashboard/chat` | • **Overview:** Active agents, running tasks, pending `I3` approvals, `W42` compute budget summary, system health (`K8`), recent artifacts.<br>• **Conversations & Sessions:** `H2` Chat interface, session switcher (`A9`), history (`A10`), file context picker (`G6`), multimodal uploads (`J1`–`J7`), live steering (`M4`). |
| **2. Agents & Execution** | `/dashboard/agents`<br>`/dashboard/tasks`<br>`/dashboard/workspaces` | • **Agent Management:** Registry (`E5`), Agent Roles (`E4`), default profiles/models.<br>• **Subagents:** Live delegation tree (`E1`, `E9`), parallel runs (`E2`).<br>• **Tasks & History:** Task list, `task_events` timeline, `G7` checkpoint markers.<br>• **Workflow Pipelines & Batches:** DAG builder/runner (`M6`), batch jobs (`M5`), Goals (`M2`).<br>• **Workspaces & Files:** `G1` roots, file browser (`G2`), diff/patch (`G3`), Git status (`G4`), Checkpoints & Rollback (`G8`), Artifacts (`G5`). |
| **3. Capabilities & Memory** | `/dashboard/capabilities`<br>`/dashboard/automation` | • **Providers & Models:** `L2` providers, API key rotation (`I4`), health test, model pricing (`F`).<br>• **Skills Management:** `C4`/`C5` skills, `C6` validation status, `M1` pending self-learned skills.<br>• **Tools & Integrations:** `D1` Tool Registry, `D7` MCP servers, `D8` custom tools, `M7` schemas.<br>• **Memory Management:** `B1`–`B6` User/Project/Session memories, `memories_fts` search & curation.<br>• **Automation & Channels:** `F1`–`F2` Cron/scheduled jobs, `F4` Event hooks, `F5` Webhooks, `F6` Heartbeat, `H5`–`H7` Telegram/Discord/WhatsApp channels. |
| **4. Security & Governance** | `/dashboard/security` | • **Approvals Queue:** Pending & historical `I3` approvals with parameter-bound payload diff.<br>• **Permissions:** `I1` Presets (`Restricted`, `Standard`, `Trusted`) & `I2` Allow/Deny tool lists (`D9`).<br>• **Security Settings & Devices:** `H10` Paired devices & revocation, `I5` sandbox & resource limits, `I4` secret references.<br>• **Audit Logs:** Read-only, redacted `audit_logs` (`I7`) with filters & export. |
| **5. Observability & System** | `/dashboard/observability`<br>`/dashboard/system` | • **Logs & Observability:** `K2` Structured logs, `K1` distributed traces (`K9` Debugging UI), `K3` errors, `D11` tool executions, `K4` live metrics.<br>• **Token & Cost Tracking:** `K5` usage charts/tables, `W42` Compute Budget caps (`compute_budgets`).<br>• **Notifications:** Full `H8` notification inbox.<br>• **System Configuration & Backups:** `L5` config, Beginner/Advanced mode setting, `L6`/`M8` Import/Export, `M9` WAL-safe Backup & Restore. |

---

## 8. World Map Specification (`W24`, `custom_map_pins`)

### 8.1 Minimap (World HUD Top-Left)

- Compact `160×160 px` (`PROPOSED`) square/rounded frame showing immediate surrounding terrain, player marker (centered arrow/dot), nearby discovered locations, active quest direction indicator, and nearby `W41` workspace stations.
- Clicking the minimap or pressing `M` opens the Expanded World Map.

### 8.2 Expanded World Map (`/map` or Full-Screen Overlay)

- **Canvas & Controls:** Interactive zoom (`0.5×` to `4.0×` via scroll/buttons) and click-drag pan, plus "Center on Player" button.
- **Map Elements:**
  1. **Player Marker:** Distinct directional marker showing current `player_state` coordinates and facing.
  2. **Biome Markers & Boundaries (`W1`):** Visual region labels and subtle borders for all 8 biomes (`Meadow`, `Forest`, `Coast`, `Swamp`, `Desert`, `Snowfield`, `Enchanted Forest`, `Volcanic`).
  3. **Locked & Undiscovered Regions:**
     - **Locked Biomes:** Visually dimmed with a lock icon and tooltip showing required Player Level (`W30`, e.g., `Unlocks at Lv 5`).
     - **Fog of War (`world_chunk_deltas` `fog_of_war`):** Unexplored chunks rendered as opaque/misty parchment tiles; cleared dynamically as the player explores (`W24`).
     - **Secret Areas (`W7`):** Never revealed on the map prior to physical discovery—appear only after `discovered = 1`.
  4. **Location Pins (`world_locations`):** Distinct icons for `Village`, `Town`, `Hub`, `Cave`, `Dungeon`, `Mine`, `Ruins`, `Outpost`, `Boss Arena`, `Secret Area`, plus linked `W41` Workspace badges.
  5. **Quest Markers (`quests`):** Gold `!` / `?` or compass markers for active/available quests.
  6. **Custom Pins (`custom_map_pins`):**
     - Click/right-click anywhere on discovered terrain to place a custom pin.
     - Fields: `label` (required), `category` (`resource` | `danger` | `workspace` | `landmark` | `note`, `PROPOSED`), `notes` (optional multi-line text).
     - Editable and deletable (`POST /api/v1/world/pins`, `DELETE /api/v1/world/pins/{id}`).
  7. **Map Legend & Filter Toggles:** Collapsible legend on the right allowing users to toggle visibility of Biomes, Locations, Quests, Custom Pins, and Agent Workspaces.

---

## 9. Progression Interface Specification (`W21`, `W29`, `W30`)

Craftoria's Progression Interface tracks **player world progression only**—never agent permissions, agent skills, compute budget (`W42`), or backend task completion (`CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 8.5).

### 9.1 Surfaces & Tabs (`/progression` or Modal Overlay)

| Tab / Section | Data Source | Contents & Behavior |
|---|---|---|
| **Player Level & XP** | `player_progression` (`player_xp`, `player_level`) | Current level, XP progress bar to next level, recent XP sources (idempotent `W29` events). |
| **Quest Board** | `quests` (`GET /api/v1/quests`) | Filterable list (`Active`, `Available`, `Completed`). Clearly distinguishes `world` quests from `agent_linked` quests. Completed quests show **"Claim Reward"** (`POST /api/v1/quests/{id}/claim`, idempotent via `reward_claimed_event_id`). |
| **Achievements** | `player_progression.achievements_json` | Grid of earned and locked world/exploration milestones with unlock criteria. |
| **Unlockable Locations & Biomes** | `player_progression.unlocked_biomes_json`, `world_locations` | Visual tracker of the 8 biomes and discovered vs. undiscovered locations. |
| **World Skills** | `player_progression.world_skills_json` | World-only abilities (e.g., gathering speed, mining tier, stamina efficiency, magic spells using `W32` Mana). Explicitly labeled *"World Only — Does not affect AI Agents"*. |
| **Exploration Progress** | `world_chunk_deltas`, `world_locations` | Percentage of Overworld chunks cleared and Secret Areas found (`W7`). |
| **Cosmetics & Customization** | `player_progression.cosmetics_json`, `player_state.equipped_json` | Selectable player outfits, hats, and companion/pet cosmetics earned via progression. |
| **Progression Notifications** | `notifications` / World Toast | Non-intrusive toast banner on level-up, biome unlock, or achievement (does not steal focus during active typing or approval dialogs). |

---

## 10. Beginner and Advanced Modes

Craftoria uses **one unified application** with a persistent `ui_mode` preference (`'beginner' | 'advanced'`, stored in `app_settings` via `L5` and cached locally).

### 10.1 Switching & Persistence

- **Switcher Location:** Accessible in the **Quick Control Popup** header pill and **Dashboard Top Bar** / **System Settings**.
- **Behavior on Switch:** Immediately updates UI visibility without reloading the page, restarting backend tasks, or altering permissions/data. User settings (selected workspace, active session, permission profile) are preserved identically.

### 10.2 Mode Comparison Matrix

| Capability Area | Beginner Mode (Default for New Users, `PROPOSED`) | Advanced Mode |
|---|---|---|
| **Onboarding & Setup** | Guided 3-step setup (Add Provider Key → Pick Workspace → Choose `Restricted`/`Standard` preset). | Direct access to all config tabs, custom provider URLs, and raw TOML/JSON views. |
| **Navigation & Labels** | Plain-English labels (e.g., *"Safe Rules"* instead of *"Permission Profiles"*); hides low-level tabs (`Hooks`, `Webhooks`, `Tool Schemas`, `Distributed Traces`). | All 5 sidebar groups and all diagnostic/developer tabs visible. |
| **Chat & Prompting** | Clean chat input, simple file attach, preset model selector (`Fast` / `Balanced` / `Capable`). | Model parameters, context compaction trigger (`A5`), system prompt inspection, raw tool-call payloads. |
| **Agents & Subagents** | Single Main Agent view; subagents shown as simple progress checklist. | Full Agent Registry (`E5`), Role editor (`E4`), `subagent_runs` tree (`E1`, `E9`), parallel concurrency controls. |
| **Permissions & Security** | Preset selector (`Restricted`, `Standard`, `Trusted`) + plain-English `I3` approval cards. | Custom `rules_json` allow/deny tool lists (`I2`), sandbox limits (`I5`), audit log filters (`I7`), device tokens (`H10`). |
| **Workflows & Automation** | Simple recurring task builder (*"Every day at 9am"*). | Raw cron expressions (`F1`), event hooks (`F4`), HMAC webhooks (`F5`), DAG workflow builder (`M6`), batches (`M5`). |
| **Observability** | Simple task status + monthly spend summary (`K5`). | `K1` Trace waterfalls (`correlation_id`), `K2` structured log stream, `D11` raw execution payloads, `K4` runtime metrics. |

---

## 11. Design System

Craftoria pairs a **crisp, readable, professional Control Dashboard** with a **cozy top-down 2D pixel-art World View**. Dashboard components use standard, clean modern typography and flat/elevated surfaces—**never** forced pixel fonts on long tables, neon cyberpunk glows, heavy glassmorphism, or decorative gradients.

### 11.1 Color Palette (`PROPOSED` Semantic Tokens)

| Token | Light Mode (Dashboard) | Dark Mode (Dashboard & World HUD) | Usage |
|---|---|---|---|
| `--bg-canvas` | `#F8F9FA` | `#121417` | Main Dashboard background |
| `--bg-surface` | `#FFFFFF` | `#1A1D21` | Cards, panels, tables, Quick Control |
| `--bg-subtle` | `#EEF1F4` | `#23272D` | Hover states, table headers, secondary badges |
| `--border-default` | `#D8DEE4` | `#2E343B` | Hairline 1px borders |
| `--text-primary` | `#16181D` | `#F0F2F5` | Primary headings & body (>= 7:1 contrast) |
| `--text-secondary` | `#525B66` | `#9BA4B0` | Captions, timestamps, metadata (>= 4.5:1) |
| `--accent-primary` | `#2F6FED` | `#4D8BFF` | Primary CTAs, active nav, focus rings |
| `--status-success` | `#1A7F37` | `#3FB950` | `COMPLETED`, `healthy`, `approved` |
| `--status-warning` | `#9A6700` | `#D29922` | `AWAITING_APPROVAL`, `WAITING_FOR_INPUT`, `PAUSED` |
| `--status-danger` | `#CF222E` | `#F85149` | `FAILED`, `denied`, `Prohibited`, `error` |
| `--status-info` | `#0969DA` | `#58A6FF` | `RUNNING`, `PLANNING`, `CREATED` |
| `--world-hud-bg` | — | `rgba(22, 24, 29, 0.88)` | High-contrast World HUD overlay panels |

### 11.2 Typography

- **Dashboard UI Sans:** `Inter, system-ui, -apple-system, sans-serif` (Body `14px / 1.5`, Table/Code `13px`, H1 `24px / 600`, H2 `18px / 600`, H3 `15px / 600`).
- **Monospace (Logs, Paths, IDs, JSON, Commands):** `JetBrains Mono, ui-monospace, monospace` (`12.5px / 1.45`).
- **World HUD Accent (Optional):** Crisp pixel-inspired display font **only** for World biome banners or level-up headers—never for body copy, approvals, or task details.

### 11.3 Spacing, Grid, Radius & Shadows

- **Spacing Scale:** `4px` base unit (`4, 8, 12, 16, 24, 32, 48px`).
- **Layout Grid:** Dashboard uses `240px` collapsible left sidebar + fluid main content (`max-width: 1440px`, `12-column` responsive CSS grid, `16px`–`24px` gutter).
- **Border Radius:** Dashboard: `6px` (inputs/buttons), `8px` (cards/modals), `9999px` (status pills). World HUD: `4px` crisp corners to harmonize with pixel art.
- **Shadows:** Minimal 1px borders (`--border-default`) preferred over heavy drop shadows; popovers/modals use subtle `0 8px 24px rgba(0, 0, 0, 0.16)`.
- **Iconography:** Unified 16px/20px outline stroke icon set (e.g., Lucide-style) in Dashboard & Quick Control; 16×16 / 32×32 pixel-art icons inside World Inventory/Map/HUD.

---

## 12. Component Specifications

Craftoria standardizes **20 reusable UI components** across Presentation (`apps/web/src/components/`):

| # | Component | Purpose & Key Variants | Accessibility & State Rules |
|---:|---|---|---|
| 1 | **Button** | `primary`, `secondary`, `ghost`, `danger` (`sm`, `md`, `lg`) | `disabled` + spinner on async submit; `aria-busy` |
| 2 | **TextInput / TextArea** | Text, password (with reveal toggle), search, multi-line prompt | Visible `<label>`, inline validation error, `aria-invalid` |
| 3 | **Select / Dropdown** | Model/provider picker, workspace selector, filter menus | Keyboard arrow navigation, `role="listbox"`, search filter |
| 4 | **Modal / Dialog** | Detail views, file preview, Skill/MCP install review | Focus trap, `Escape` close, restores focus on close |
| 5 | **Confirmation Dialog** | Destructive ops (`DELETE`, `rollback`, `restore`, `cancel task`) | Explicit action verb button (never generic "OK"); `confirm=true` guard |
| 6 | **Popover** | Quick Control Popup, notification dropdown, map pin editor | Anchored positioning, `Escape` / outside-click close |
| 7 | **Tabs** | Secondary navigation inside Dashboard groups | `role="tablist"`, arrow-key switching, URL hash/query sync |
| 8 | **Tooltip** | Icon explanations, truncated paths, locked biome requirements | Triggered on hover **and** keyboard `:focus-visible` |
| 9 | **Notification / Toast** | Real-time `H8` alerts (`info`, `warning`, `error`, `approval`) | `aria-live="polite"` (or `assertive` for critical errors); non-blocking |
| 10 | **Status Indicator / Badge** | Task/Agent/Provider/Approval state | **Always pairs color + icon + text label** (never color-only) |
| 11 | **Data Table** | Tasks, `audit_logs`, `tool_executions`, `usage_records`, `devices` | Sortable headers, pagination/cursor load, horizontal scroll or card stack on mobile |
| 12 | **Card** | Overview KPIs, Agent cards, Approval cards, World Quest cards | Compact padding (`16px`), max 3–4 data points per summary card |
| 13 | **Sidebar & Topbar Nav** | 5-group Dashboard nav, breadcrumbs, Beginner/Advanced toggle | Collapsible on small screens; `aria-current="page"` |
| 14 | **Code / Diff Viewer** | `G3` patches, `D3` terminal output, `M7` JSON schemas | Monospace, line numbers, secret-redacted (`[REDACTED]`), copy button |
| 15 | **Approval Card (`I3`)** | Parameter-bound approval review (Summary, Risk Tier, Exact Args) | Prominent **Approve** / **Deny** buttons, optional note, expiry countdown |
| 16 | **Empty State** | Zero tasks, no providers configured, empty workspace/memory | Clear explanation + single primary CTA (e.g., *"Add AI Provider"*) |
| 17 | **Loading / Skeleton** | Initial route load, paginated table fetch, streaming cursor | Skeleton placeholders for layout stability; never blocks unrelated UI |
| 18 | **Error Banner** | `401`, `403`, `502` provider error, offline notice, WS reconnect | Plain-English message, `correlation_id` (expandable), Retry button |
| 19 | **Drawer / Slide-Over** | World Inventory (`W26`), Equipment (`W27`), Task Detail inspection | Non-destructive overlay; keyboard `Escape` dismissible |
| 20 | **Command Palette** | `Ctrl+K` quick jump across routes, agents, sessions, and actions | Fuzzy search, keyboard-only navigation |

---

## 13. Interaction and Behavior Specifications

All backend interactions reference [CRAFTORIA-API-CONTRACT.md](./CRAFTORIA-API-CONTRACT.md) and [CRAFTORIA-SECURITY-ARCHITECTURE.md](./CRAFTORIA-SECURITY-ARCHITECTURE.md).

| Interaction | Trigger | Expected Behavior & UI Feedback | Backend Interaction | Success / Error / Loading & Permissions |
|---|---|---|---|---|
| **1. Open/Close Quick Control** | Click HUD button or `Ctrl+.` | Slides open anchored bottom-right; focuses first interactive element; `Escape` closes. | Subscribes/reads cached `tasks`, `agents`, `notifications` via WS. | **Success:** Live status shown. **Error:** Shows offline banner if WS down. **Perms:** `I8` session. |
| **2. World ↔ Dashboard** | Click *"Open Control Dashboard"* or `Ctrl+Shift+D` | Navigates to `/dashboard`; unmounts/pauses PixiJS ticker without stopping backend tasks. Returning to `/` resumes or lazy-mounts PixiJS. | None (client routing; WS stays connected). | **Loading:** Dashboard renders immediately without waiting for PixiJS. **Perms:** `I8` session. |
| **3. Select Agent & Inspect Task** | Click `W38` Worker/`W13` Subagent in World, or row in `/dashboard/tasks` | Opens Task Inspection Drawer/Page showing status, plan steps, `correlation_id`, `tool_executions`, and `G7` checkpoints. | `GET /api/v1/tasks/{id}`, `GET /api/v1/tasks/{id}/events`, `GET /api/v1/tasks/{id}/subagents`. | **Loading:** Skeleton timeline. **Error:** `404` / inline error banner. **Perms:** `tasks:read`. |
| **4. Approve / Reject Action (`I3`)** | Click **Approve** or **Deny** on `I3` Approval Card (Quick Control or Dashboard) | Displays exact `action_type`, `risk_tier`, and `payload_redacted_json`. Disables buttons while submitting; updates task status immediately via WS. | `POST /api/v1/approvals/{id}/decide` (`approved`/`denied`, optional `note`). | **Success:** Card closes, task resumes/halts. **Error:** `409 APPROVAL_ALREADY_DECIDED` refreshes state; `403` if unauthorized. **Perms:** `approvals:decide` (owner). |
| **5. Pause / Resume / Cancel Task** | Click Pause, Resume, or Cancel (Cancel opens Confirmation Dialog) | Pause/Resume toggles immediately; Cancel warns about cascading `subagent_runs` (`E9`) and `D4` process kill. | `POST /api/v1/tasks/{id}/pause`, `/resume`, `/cancel` (or WS `command task.cancel`). | **Loading:** Button spinner. **Error:** `409` invalid state transition. **Perms:** `tasks:write`. |
| **6. Switch Provider & Model** | Select model in Quick Control dropdown or `/dashboard/capabilities` | Updates agent's preferred model; warns if selected model lacks tool/vision support for active task. | `PATCH /api/v1/agents/{id}` (`preferred_model_id`). | **Success:** Toast confirmation. **Error:** `400`/`422` validation error. **Perms:** `agents:write`. |
| **7. Open Quest Board & Claim** | Click `Quests` HUD button (`Q`) or `/progression` | Opens Quest Board (`World` vs `Agent-Linked` tabs). Clicking **Claim Reward** on completed quest disables button and animates XP bar (`W29`). | `GET /api/v1/quests`, `POST /api/v1/quests/{id}/claim`. | **Success:** `progression.updated` WS event updates XP/Level. **Error:** `409` already claimed (idempotent). **Perms:** `I8` session. |
| **8. Unlock Biome / Discover Location** | Player levels up (`W30`) or walks into undiscovered `world_locations` / `W7` | World toast announces discovery; Map clears Fog of War and adds permanent location pin. | `POST /api/v1/world/actions` / `GET /api/v1/progression`. | **Success:** `world.discovery_unlocked` persists in SQLite. **Error:** Locked biome blocks entry with level tooltip. |
| **9. Create / Edit Map Pin** | Click terrain on Expanded Map (`M`) | Opens compact Pin Popover (`label`, `category`, `notes`). Saving renders pin immediately. | `POST /api/v1/world/pins`, `DELETE /api/v1/world/pins/{id}`. | **Success:** Persisted across restarts. **Error:** `400` empty label. **Perms:** `I8` session. |
| **10. Open Inventory & Craft/Equip** | Click `Inventory` HUD button (`I`) | Opens Inventory & Equipment Drawer (`inventory_items`, `equipped_json`). Selecting crafting station shows `W18` recipes. | `GET /api/v1/world/inventory`, `POST /api/v1/world/craft`. | **Success:** `world.inventory_changed` updates slots. **Error:** `422` insufficient `W28` materials. |
| **11. Switch Beginner / Advanced Mode** | Click Mode Pill in Quick Control or Dashboard Topbar | Instantaneous UI complexity toggle; preserves current route, active session, and all backend settings. | `PATCH` system/app setting (`L5`) + local state sync. | **Success:** Non-intrusive toast. **Error:** Local preference still applies if offline. |

---

## 14. Responsive Design

Desktop (`>= 1280px`) is the primary target, with intentional layout adaptation—never naive shrinking—across smaller viewports:

| Breakpoint | World View (`/`) Adaptation | Quick Control & Modals | Control Dashboard (`/dashboard`) Adaptation |
|---|---|---|---|
| **Desktop (`>= 1280px`)** | Full viewport canvas; top-left Minimap + status; bottom action bar. | Anchored `380px` popover bottom-right; centered modals (`640px`–`800px`). | Fixed `240px` left sidebar + multi-column KPI/detail grid + full Data Tables. |
| **Small Laptop (`1024px–1279px`)** | Full viewport; slightly more compact HUD padding. | Anchored `360px` popover; modals `max-width: 90vw`. | Collapsible `200px` (or icon-rail `64px`) sidebar; 2-column grid. |
| **Tablet (`768px–1023px`)** | Full viewport; touch-friendly tap targets (`>= 44×44px`); optional on-screen interact button. | Anchored bottom-right sheet (`400px` max); drawers `75vw`. | Slide-over drawer sidebar via hamburger button; single/2-column cards; horizontally scrollable tables. |
| **Mobile (`< 768px`)** | Simplified HUD (Minimap collapses to icon button; compact HP/Agent status pill); virtual touch D-pad + `[Interact]` button. | **Bottom Sheet** (`100vw`, max `75vh` height) instead of floating corner popover; full-screen modals. | Bottom/slide-over navigation bar; single-column layout; Data Tables transform into stacked summary cards; Chat & Approvals prioritized for quick mobile triage. |

---

## 15. Accessibility

1. **Keyboard Navigation:** Every Dashboard route, Quick Control Popup, Modal, Drawer, and World HUD button is 100% reachable via `Tab` / `Shift+Tab`, `Enter`/`Space`, and arrow keys (for Tabs/Dropdowns).
2. **Focus Indicators:** High-visibility `2px solid var(--accent-primary)` `:focus-visible` outline with `2px` offset across both light and dark themes.
3. **Screen Reader Labels:** Semantic HTML (`<nav>`, `<main>`, `<aside>`, `<button>`), `aria-label` on icon-only HUD buttons, `aria-live="polite"` for task status updates and toasts, and `role="alertdialog"` for `I3` Approval prompts.
4. **Color Contrast:** Minimum **WCAG 2.1 AA** (`4.5:1` normal text, `3:1` large text/UI controls) across Dashboard and World HUD overlays.
5. **Non-Color-Only Status Indicators:** Every status badge (`RUNNING`, `AWAITING_APPROVAL`, `FAILED`, `COMPLETED`) pairs color with a distinct icon and explicit text label.
6. **Reduced Motion:** Honors `prefers-reduced-motion: reduce` and Craftoria's in-app *"Reduce Animations"* toggle (`Section 7.5`)—disabling PixiJS ambient particles, weather overlays, camera shake, and UI slide transitions.
7. **Text Scaling:** Uses relative `rem` units so browser zoom (`100%`–`200%`) and OS font scaling work without clipping Dashboard text.
8. **Accessible Forms:** Explicit `<label for="...">`, `aria-describedby` for helper/error text, and clear inline validation.
9. **Keyboard Alternatives for World Interactions:** Users never *have* to walk in the 2D world to control agents—all agent tasks, approvals, artifacts (`G5`), and workspace controls (`G1`) are accessible via `Ctrl+K`, Quick Control (`Ctrl+.`), or `/dashboard`.

---

## 16. Performance Requirements

Craftoria targets smooth responsiveness on low-end laptops with limited RAM and integrated graphics (`CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 10.3):

1. **Lazy Loading of PixiJS:** PixiJS (`pixi.js`) and world rendering modules are dynamically imported (`import('./world/engine')`) **only** when entering `/` (World View) or `/map`. Navigating directly to `/dashboard` or `/login` loads **zero** PixiJS code or textures.
2. **World vs. Dashboard Separation:** When switching from `/` to `/dashboard`, the PixiJS animation ticker pauses and non-visible world chunk textures are eligible for unloading.
3. **Component & Route Splitting:** SvelteKit/Vite route-based code splitting ensures heavy Dashboard views (e.g., DAG workflow editor, log viewer) load on demand.
4. **Asset Bundle Strategy (`Section 9.7`):** Biome tilesets and spritesheets are grouped into lazy bundles (`Core UI`, `Player`, `Meadow`, ..., `Volcanic`, `NPC`, `Audio`). Only the active biome + adjacent transition chunks are kept in GPU memory; unused biome textures are unloaded.
5. **Viewport Culling & Entity Caps:** PixiJS renders only tiles/sprites inside the camera viewport plus a small margin, throttling off-screen entity updates.
6. **UI Animation Constraints:** No continuous CSS blur/backdrop-filter animations or heavy SVG filters on Dashboard tables.
7. **World Rendering Fallback:** If WebGL/WebGPU context creation fails or is disabled by user preference, `/` gracefully displays a clean **"World Renderer Unavailable — Text Mode"** card with direct buttons to Quick Control, `/dashboard`, and plain-text task/worker status.
8. **WebSocket Update Efficiency:** High-frequency `world.*` events are coalesced/throttled by `H4` and processed via `requestAnimationFrame` batching in the client so world animations never starve Dashboard responsiveness.

### Proposed Performance Budgets (`PROPOSED` — Requires Prototype Validation)

Per `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` (Section 10.3), final FPS/RAM numbers must be benchmarked on target hardware; the following are initial engineering targets:

| Metric | `PROPOSED` Target | Scope |
|---|---|---|
| **Dashboard Initial JS Payload** | `< 250 KiB` gzipped (excluding PixiJS) | `/dashboard` |
| **Dashboard Route Switch** | `< 100 ms` | `/dashboard/*` |
| **World View Frame Rate** | `30–60 FPS` on integrated GPU | `/` (with viewport culling) |
| **Client Memory Footprint** | `< 150 MiB` (Dashboard) / `< 400 MiB` (World View) | Browser tab |
| **WS Event Batching** | Max `20 Hz` world visual updates; immediate for `approval.requested` | `H4` client store |

---

## 17. Loading, Empty, Error, and Offline States

| State | World View (`/`) | Control Dashboard (`/dashboard`) |
|---|---|---|
| **Loading** | Lightweight loading bar while fetching `GET /api/v1/world` and active biome bundle; HUD shell remains interactive. | Route-level skeleton cards/rows; topbar and sidebar remain immediately interactive. |
| **Empty** | New player starts in Hub (`W8`) with guided first-quest prompt; unconfigured agent shows idle worker at Guild (`W14`). | Clear Empty State card with explanation + single CTA (e.g., *"No AI Providers Configured → Add Provider"*, *"No Workspaces → Register Workspace"*). |
| **Error** | Failed sprite/asset load logs warning and renders placeholder tile/sprite **without crashing** (`Section 10.2`). Failed action shows non-blocking toast. | Inline Error Banner with plain-English cause, `correlation_id`, and **Retry** button; `401` redirects to `/login`; `403` explains missing permission. |
| **Offline / No AI Provider (`Principle 10`)** | World View, Exploration, Farming, Crafting, Inventory, Map, and Quests remain **100% playable** offline from AI providers. | Dashboard opens normally; users can browse `sessions`/`messages`, `artifacts`, `workspaces`, `memories`, `audit_logs`, and `settings`. Chat prompt input shows *"Configure an AI provider to run new tasks"* instead of crashing. |
| **WebSocket Disconnected** | Topbar shows subtle *"Reconnecting…"* pill; exponential backoff reconnects and reconciles missed state via REST (`AC-H4-002`). | Same non-blocking reconnect banner; manual refresh fallback works via REST. |

---

## 18. Frontend Architecture Recommendations

1. **Directory Structure (`apps/web/src/`):** Aligns with `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 2.5 (`routes/`, `components/`, `world/`, `dashboard/`, `controls/`, `services/`).
2. **Svelte 5 Runes State Layer (`services/stores/`):**
   - Separate reactive stores for `authStore`, `agentTaskStore`, `approvalStore`, `notificationStore`, `uiModeStore` (`beginner` | `advanced`), and `worldStore`.
   - `worldStore` subscribes to `world.*` and `progression.*` events and **never** mutates `agentTaskStore` or `approvalStore`.
3. **Single WebSocket Client (`services/ws.ts`):**
   - One shared connection per tab using cookie or `Sec-WebSocket-Protocol` / initial `auth` frame (never URL query tokens).
   - Subscribes dynamically to `tasks`, `notifications`, `system`, `session:{id}` (when Chat open), and `world` (only when World View mounted).
   - Handles `4401` close code by clearing session state and redirecting to `/login`.
4. **PixiJS Isolation Boundary (`world/engine.ts`):**
   - Loaded strictly via dynamic `import()` inside `/` and `/map`. Exposes `mount()`, `pause()`, `resume()`, `destroy()` lifecycle methods.
5. **XSS-Safe Rendering (`H2`):**
   - All LLM markdown, tool outputs, and `I10`-delimited external content pass through a strict sanitizer (e.g., DOMPurify / safe AST renderer) before DOM insertion; raw HTML tags from model/tool output are escaped.

---

## 19. Feature-to-UI Traceability (All 153 Features)

Every one of the **111 Agent Features (`A1`–`M9`)** and **42 World Features (`W1`–`W42`)** is accounted for below:

### 19.1 Agent Features (111)

| ID | Feature Name | Primary UI Surface / Route | Secondary / Backend-Only Notes |
|---|---|---|---|
| **A1** | Autonomous Tool-Calling Loop | `/dashboard/tasks` (Timeline) + World `W38` | Backend runtime loop; projected via World Event Adapter |
| **A2** | Multi-Step Reasoning | `/dashboard/observability` (`K9` Debugging) | Backend planning; inspectable in Task Detail |
| **A3** | Tool Calling | `/dashboard/tasks` + `/dashboard/chat` (Tool cards) | Backend schema/perm check before execution |
| **A4** | Context Management | **Backend-only** (Token meter in `/dashboard/chat`) | Advanced Mode can inspect context stats |
| **A5** | Context Compaction | `/dashboard/chat` (Compaction banner & trigger) | Preserves raw `messages` in SQLite |
| **A6** | Provider Router | `/dashboard/capabilities` (Providers) + Quick Control | Model/provider selection |
| **A7** | Model Fallback | `/dashboard/observability` (Logs/Traces) + Chat notice | Backend automatic failover |
| **A8** | Response Streaming | `/dashboard/chat` (`H2`) | Live WS `stream.*` deltas |
| **A9** | Session Management | `/dashboard/chat` (Session sidebar) | Create, pause, archive, switch |
| **A10** | Conversation History | `/dashboard/chat` + `/dashboard/observability` | Works offline from AI providers |
| **B1** | Persistent Memory | `/dashboard/capabilities` (Memory tab) | Curated long-term memory list |
| **B2** | User Memory | `/dashboard/capabilities` (Memory -> User) | Personal instructions & preferences |
| **B3** | Project Memory | `/dashboard/capabilities` (Memory -> Project) | Scoped per `workspace_id` |
| **B4** | Session Memory | **Backend-only** | Ephemeral session working state |
| **B5** | Memory Search | `/dashboard/capabilities` (Memory search bar) | Uses `memories_fts` |
| **B6** | Memory Curation, Update & Isolation | `/dashboard/capabilities` (Memory edit/delete) | Enforces `scope_type`/`scope_id` |
| **C1** | SKILL.md Standard | **Backend-only** (Skill editor/viewer in `/dashboard/capabilities`) | Markdown + frontmatter parser |
| **C2** | Dynamic Loading | **Backend-only** | Runtime instruction injection |
| **C3** | Progressive Disclosure | **Backend-only** | Staged metadata -> full skill load |
| **C4** | Skill Discovery | `/dashboard/capabilities` (Skills list/search) | Browse & assign enabled skills |
| **C5** | Skill Installation & Management | `/dashboard/capabilities` (Skills) + CLI (`L4`) | Install, toggle, update, remove |
| **C6** | Skill Validation | `/dashboard/capabilities` (Validation status badge) | Shows `valid` / `invalid` errors |
| **D1** | Tool Registry | `/dashboard/capabilities` (Tools tab) | Lists built-in, custom, MCP tools |
| **D2** | Filesystem Tools | **Backend-only** (Actions visible in Task Timeline/`G2`) | Confined by `I6` |
| **D3** | Terminal Tools | `/dashboard/chat` + `/dashboard/tasks` + `I3` Approval Card | Secret-redacted output (`I4`) |
| **D4** | Process Management | `/dashboard/observability` (Active processes / Kill) | Tied to `M4` task cancel |
| **D5** | Web Search & Fetch | `/dashboard/chat` (Cited sources) + `/dashboard/tasks` | `I10` untrusted output badge |
| **D6** | Browser Automation | `/dashboard/tasks` (Screenshot `G5` preview) + `I3` Approval | Isolated browser context |
| **D7** | MCP Integration | `/dashboard/capabilities` (MCP Servers tab) | Trust approval (`trust_approved`) & health |
| **D8** | Custom Tools | `/dashboard/capabilities` (Tools -> Add Custom) | JSON schema & risk tier |
| **D9** | Tool Permissions | `/dashboard/security` (Permissions) | Hidden from `D10`/`M7` when denied |
| **D10** | Tool Discovery | **Backend-only** | Runtime agent tool search |
| **D11** | Execution Logs | `/dashboard/observability` (Tool Executions) | Redacted inputs/outputs |
| **E1** | Subagent Delegation | `/dashboard/agents` + `/dashboard/tasks` + World `W13` | Subagent tree & brief inspection |
| **E2** | Parallel Execution | `/dashboard/tasks` + World `W13`/`W38` | Concurrent task/subagent view |
| **E3** | Agent Isolation | **Backend-only** | Enforced per context/memory/workspace |
| **E4** | Agent Roles | `/dashboard/agents` (Roles tab) + World `W14` | Role prompt & default profile |
| **E5** | Agent Registry | `/dashboard/agents` (Agents tab) + Quick Control | Create, enable/disable, status |
| **E6** | Agent Communication | `/dashboard/observability` (`K9` Debugging) | Typed parent-child messages |
| **E7** | Agent Lifecycle | Quick Control + `/dashboard/agents` | Start, pause, resume, terminate |
| **E8** | Result Aggregation | `/dashboard/chat` + `/dashboard/tasks` | Synthesized final deliverable |
| **E9** | Parent-Child Tracking | `/dashboard/tasks` (Lineage tree) + `K9` | Cascading cancel & cost attribution |
| **F1** | Cron Jobs | `/dashboard/automation` (Jobs tab) | Schedule builder / cron expr |
| **F2** | One-Time & Recurring Jobs | `/dashboard/automation` (Jobs tab) + Chat/CLI | Misfire policy & next run |
| **F3** | Background Tasks | `/dashboard/tasks` + Notifications (`H8`) | Runs when World View closed |
| **F4** | Event Hooks | `/dashboard/automation` (Hooks tab, Advanced) | Loop-depth guard (`max_depth`) |
| **F5** | Webhooks | `/dashboard/automation` (Webhooks tab, Advanced) | Route URL, secret rotation (`I4`) |
| **F6** | Heartbeat | `/dashboard/agents` (Heartbeat interval) | Respects `W42` budget |
| **F7** | Persistent Job State | **Backend-only** | SQLite WAL durability |
| **F8** | Retry Mechanism | `/dashboard/tasks` (Retry button & attempt count) | Bounded backoff |
| **F9** | Pause & Resume | Quick Control + `/dashboard/tasks` | Resumes from checkpoint |
| **G1** | Workspace Management | `/dashboard/workspaces` + World `W41` | Register root paths |
| **G2** | File Read, Write & Edit | `/dashboard/workspaces` (File browser/viewer) | Boundary-checked (`I6`) |
| **G3** | Patch Management | `/dashboard/workspaces` + `I3` Approval Diff Viewer | Atomic hunk preview |
| **G4** | Git Integration | `/dashboard/workspaces` (Git tab) + `I3` Approval | Status/diff; `push` gated by `I3` |
| **G5** | Artifact Management | `/dashboard/workspaces` (Artifacts) + World `W40` | Downloadable deliverables |
| **G6** | File Context References | `/dashboard/chat` (Attach File/Lines picker) | Validated against `I6` |
| **G7** | Automatic Checkpoint | `/dashboard/workspaces` (Checkpoints) + Task Timeline | Pre-edit snapshots |
| **G8** | Rollback | `/dashboard/workspaces` (Rollback Confirmation Dialog) | Audited in `I7` |
| **H1** | Web UI | All Routes (`/`, `/dashboard/*`, `/login`) | Svelte 5 + TypeScript + PixiJS |
| **H2** | Chat Interface | `/dashboard/chat` | Streaming, attachments, XSS-safe |
| **H3** | Centralized Gateway | **Backend-only** (Axum API) | Single auth/rate-limit entry |
| **H4** | WebSocket | **Backend/Client Transport** (Reconnect banner in Topbar) | Real-time state sync |
| **H5** | Telegram Integration | `/dashboard/automation` (Channels tab) | Allowlist + bot token (`I4`) |
| **H6** | Discord Integration | `/dashboard/automation` (Channels tab) | Allowlist + bot token (`I4`) |
| **H7** | WhatsApp Integration | `/dashboard/automation` (Channels tab) | Allowlist + bridge config |
| **H8** | Notifications | World HUD Bell + Quick Control + `/dashboard/observability` | Cross-channel alerts |
| **H9** | Multi-Channel Sessions | **Backend-only** (Channel badge in `/dashboard/chat`) | Synced across Web/CLI/Channels |
| **H10** | Device Authentication | `/dashboard/security` (Paired Devices & Revoke) | Immediate WS `4401` on revoke |
| **I1** | Permission Profiles | `/dashboard/security` (Permissions) + Quick Control | `Restricted`, `Standard`, `Trusted` |
| **I2** | Allow/Deny Tool Lists | `/dashboard/security` (Permissions -> Rules, Advanced) | `Deny > Allow` |
| **I3** | Approval System | Quick Control + `/dashboard/security` (Approvals) + `H8` | Parameter-bound, fail-closed |
| **I4** | Secret Management | `/dashboard/security` (Secrets) + Provider/Channel forms | Write-only, masked preview |
| **I5** | Sandbox Execution | `/dashboard/security` (Sandbox & Limits, Advanced) | Resource caps & env stripping |
| **I6** | Workspace Isolation | **Backend-only** (Violations shown in `/dashboard/security` Audit) | Canonical path checks |
| **I7** | Audit Logs | `/dashboard/security` (Audit Logs tab) | Read-only, redacted, exportable |
| **I8** | Authentication | `/login` + `/dashboard/security` | Mandatory on Cloud/non-loopback |
| **I9** | Authorization | **Backend-only** (`403` Error Banner in UI) | Scope & profile enforcement |
| **I10** | Prompt-Injection Defense | **Backend-only** (Untrusted source badge in Chat/Logs) | Delimiting + deterministic gates |
| **J1** | Image Understanding & Input | `/dashboard/chat` (Drag/drop image upload) | Vision model routing |
| **J2** | Vision | **Backend capability** (Used by `D6` & `J1` in Chat) | Screenshot/UI analysis |
| **J3** | Image Generation | `/dashboard/chat` (Inline image preview) + Artifacts (`G5`) | Downloadable deliverable |
| **J4** | Audio Input | `/dashboard/chat` (Mic recorder / audio upload) | Size/format validated |
| **J5** | Speech-to-Text | `/dashboard/chat` (Transcribed text preview) | Editable before/after send |
| **J6** | Text-to-Speech | `/dashboard/chat` (Inline audio player) | Playable/downloadable |
| **J7** | Document Processing | `/dashboard/chat` + `/dashboard/workspaces` (Upload) | Bounded text extraction |
| **K1** | Distributed Tracing | `/dashboard/observability` (`K9` Trace waterfall) | `correlation_id` view |
| **K2** | Structured Logs | `/dashboard/observability` (Logs tab, Advanced) | Filterable, secret-redacted |
| **K3** | Error Tracking | `/dashboard/observability` (Errors tab) + Error Banners | Classified provider/tool/DB errors |
| **K4** | Runtime Monitoring | `/dashboard/observability` (Metrics) + Overview KPIs | Active tasks, WS clients, RAM/CPU |
| **K5** | Token & Cost Tracking | `/dashboard/observability` (Costs) + Overview | Micro-USD spend & token charts |
| **K6** | Task Recovery | **Backend-only** (Interrupted status shown in `/dashboard/tasks`) | Startup SQLite reconciliation |
| **K7** | Persistent Task State | **Backend-only** | SQLite WAL source of truth |
| **K8** | Health Checks | `/dashboard` Overview Health Widget + `/health` | DB, Provider, MCP, Channel status |
| **K9** | Debugging UI | `/dashboard/observability` (Diagnostics & Traces) | Advanced Mode |
| **L1** | Plugin System & Lifecycle | `/dashboard/capabilities` (Plugins/Extensions, Advanced) | Staged validation & `I3` approval |
| **L2** | Provider Adapters | `/dashboard/capabilities` (Providers tab) | OpenAI, Anthropic, Ollama, Custom |
| **L3** | API Server & OpenAI-Compat | **Backend API** (Endpoint status in `/dashboard/system`) | `/v1/chat/completions` |
| **L4** | CLI | **CLI Interface** (`craftoria ...`) | Shares backend API & permissions |
| **L5** | Configuration System | `/dashboard/system` (Settings tab) | Layered TOML/env/DB config |
| **L6** | Import & Export | `/dashboard/system` (Import / Export) | Excludes plaintext `I4` secrets |
| **L7** | Extension SDK | **Developer SDK** (No runtime UI) | Rust traits & schema helpers |
| **M1** | Self-Learning Skills | `/dashboard/capabilities` (Pending Skills) + `I3` Approval | Never auto-activates |
| **M2** | Goal Management | `/dashboard/tasks` (Goals tab) | Derived from real backend tasks |
| **M3** | Human-in-the-Loop / Clarify | `/dashboard/chat` + Quick Control + `H8` | `WAITING_FOR_INPUT` reply box |
| **M4** | Session Steering | `/dashboard/chat` + Quick Control | Redirect, pause, cancel |
| **M5** | Batch Execution | `/dashboard/tasks` (Batches tab, Advanced) | Per-item progress & retry |
| **M6** | Workflow Pipelines | `/dashboard/tasks` (Workflows tab, Advanced) | DAG builder & step monitor |
| **M7** | Tool Schema Discovery | `/dashboard/capabilities` (Tool Schema Inspector, Advanced) | JSON Schema viewer |
| **M8** | Data Export | `/dashboard/system` (Export) + `/dashboard/observability` | Redacted JSON/CSV/Markdown |
| **M9** | Backup & Restore | `/dashboard/system` (Backups tab) | WAL-safe snapshot + checksum restore |

### 19.2 World Features (42)

| ID | Feature Name | UI Surface / Component | Backend Persistence / Adapter |
|---|---|---|---|
| **W1** | Biome | World View (`/`) + Expanded Map (`/map`) + Progression | `player_progression.unlocked_biomes_json` |
| **W2** | Village | World View (`/`) + Map Pin | `world_locations` |
| **W3** | Town | World View (`/`) + Map Pin | `world_locations` |
| **W4** | Cave | World View (`/`) sub-area transition | `world_locations`, `player_state` |
| **W5** | Dungeon | World View (`/`) sub-area + Task projection | `world_agent_bindings` (`dungeon`) |
| **W6** | Overworld | World View (`/`) + Expanded Map (`/map`) | `world_state`, `world_chunk_deltas` |
| **W7** | Secret Area | World View (`/`) + Map (revealed only on discovery) | `world_locations.discovered` |
| **W8** | Hub | World View (`/`) starting home base | `world_locations` |
| **W9** | Environment | World View (`/`) weather/lighting + HUD indicator | `world_state.current_weather` |
| **W10** | Procedural Generation | World View (`/`) rendered chunks | `world_state.world_seed`, `world_chunk_deltas` |
| **W11** | NPC | World View (`/`) dialogue & merchant popovers | `world_entities` (`npc`) |
| **W12** | Boss | World View (`/`) combat/milestone encounter | `world_entities` (`boss`), `world_agent_bindings` |
| **W13** | Subagent | World View (`/`) character + Inspection Card | `world_agent_bindings` (`subagent`) |
| **W14** | Guild | World View (`/`) Hub hall + Roster/Quest board | `world_locations` |
| **W15** | Pathfinding | **World Simulation logic** (Visual movement in `/`) | Client/World sim |
| **W16** | Hitbox | **World Simulation logic** (Interaction prompts in `/`) | Client/World sim |
| **W17** | Farming | World View (`/`) plot interaction | `world_chunk_deltas` (`farm_plot`) |
| **W18** | Crafting | World View (`/`) Crafting Station Drawer | `POST /api/v1/world/craft` |
| **W19** | Gathering | World View (`/`) `[E]`/click gather prompt | `POST /api/v1/world/actions` |
| **W20** | Mining | World View (`/`) Cave/Mine ore interaction | `POST /api/v1/world/actions` |
| **W21** | Quest | World HUD + Progression (`/progression`) + Map markers | `quests`, `POST /api/v1/quests/{id}/claim` |
| **W22** | Loot | World View (`/`) chest/drop popup | `inventory_items` / `world_agent_bindings` |
| **W23** | Combat | World View (`/`) real-time top-down action + HUD | `player_state` (isolated from agents) |
| **W24** | Exploration | Expanded Map (`/map`) Fog of War + Custom Pins | `world_chunk_deltas`, `custom_map_pins` |
| **W25** | Day-Night Cycle | World View (`/`) lighting + HUD clock | `world_state.world_time_minutes`, `day_count` |
| **W26** | Inventory | World HUD Inventory Drawer (`I`) | `inventory_items` |
| **W27** | Equipment | World HUD Inventory/Character Drawer | `player_state.equipped_json` |
| **W28** | Resource | World HUD Inventory Drawer + Crafting counts | `inventory_items` |
| **W29** | XP | World HUD XP Bar + `/progression` | `player_progression.player_xp` |
| **W30** | Level | World HUD Level Badge + `/progression` | `player_progression.player_level` |
| **W31** | HP | World HUD Survival Bars (HP, Stamina, Hunger, Thirst, Temp) | `player_state` |
| **W32** | Mana | World HUD Mana Bar (World magic only) | `player_state.mana` (isolated from `W42`) |
| **W33** | Sprite | World View (`/`) PixiJS renderer | Asset Manifest lazy bundles |
| **W34** | Spritesheet | World View (`/`) PixiJS animated sprites | Asset Manifest + reduced-motion setting |
| **W35** | Tileset | World View (`/`) PixiJS culled tile layers | Biome bundles |
| **W36** | Farming Simulator | World View (`/`) crop growth stages | `world_chunk_deltas`, `world_state` |
| **W37** | Automation | World View (`/`) Hub/Outpost automation stations | `world_agent_bindings` (`automation`) |
| **W38** | Worker | World View (`/`) character + Inspection Card | `world_agent_bindings` (`worker`) |
| **W39** | Complex Task Execution | World View (`/`) Dungeon/Guild multi-stage visual | `world_agent_bindings` |
| **W40** | Artifact | World View (`/`) Artifact chest/marker + preview | `world_agent_bindings` (`artifact`) -> `artifacts` |
| **W41** | Workspace | World View (`/`) Workshop/Lab building | `world_locations.workspace_id` -> `workspaces` |
| **W42** | Compute Budget | `/dashboard/observability` (Costs) + Quick Control + Optional HUD Pill | `compute_budgets` & `usage_records` (`K5`) |

---

## 20. Unresolved Decisions

| ID | Topic | Details & Options | Source Ref |
|---|---|---|---|
| **OD-UX-1** | **Final Tile & Sprite Resolution** | `16×16 px` vs `32×32 px` base tileset and sprite frame standard (prototype benchmark required). | `IMPLEMENTATION-REF` Section 15 |
| **OD-UX-2** | **Expanded Map & Progression Routing** | Dedicated routes (`/map`, `/progression`) vs. full-screen overlays on `/` (both supported in IA; final choice affects browser back-button behavior). | This Spec Sections 4 & 8–9 |
| **OD-UX-3** | **Localhost (`127.0.0.1`) Login Screen** | Auto-paired local browser session vs. explicit `/login` screen in Local mode (linked to `OD-SEC-1`). | `API-CONTRACT` L2039; `SECURITY-ARCH` Section 28 |
| **OD-UX-4** | **Default Beginner vs. Advanced Onboarding** | Whether first-run defaults to Beginner Mode with a prominent *"Switch to Advanced"* prompt or asks during setup. | This Spec Section 10 |
| **OD-UX-5** | **Preset Naming Reconciliation** | Standardize UI labels as `Restricted` / `Standard` / `Trusted` (`SECURITY-ARCH` Section 12) vs. `Read-Only` / `Standard` / `Full-Supervised` (`FEATURE-SPECS` L4012). | `SECURITY-ARCH` Section 28 (`OD-SEC-6`) |
| **OD-UX-6** | **Default Performance Budgets** | Exact FPS, RAM, and JS bundle budgets require prototype profiling on low-end target hardware. | `IMPLEMENTATION-REF` Section 10.3 |

---

## 21. Implementation Readiness Checklist

- [x] **All 6 source documents reviewed** and cross-checked for consistency.
- [x] **World View (`/`)** defined as default opening experience with full HUD and non-blocking agent projection.
- [x] **Quick Control Popup** strictly scoped as a compact World View control surface (not a second dashboard).
- [x] **Control Dashboard (`/dashboard`)** organized into 5 clean navigation groups covering all 20 operational areas, independently accessible without PixiJS.
- [x] **World Map & Progression** completely specified and strictly decoupled from agent capabilities, `C1`–`C6` skills, and `W42`/`K5` compute budgets.
- [x] **Beginner & Advanced Modes** unified in one application with persistent state.
- [x] **Design System & 20 Reusable Components** specified with WCAG AA contrast, non-color status indicators, and reduced-motion support.
- [x] **11 Core Interactions** mapped directly to exact REST/WS endpoints and `I8`/`I9`/`I3` permission rules.
- [x] **All 153 Features (111 Agent + 42 World)** traced to exact UI surfaces or explicitly marked backend-only.
- [ ] **Prototype Validation Pending:** Resolve `OD-UX-1` through `OD-UX-6` during Phase 1–3 prototype builds.
