# Craftoria

**U World. U Agents. U Quests.**

Craftoria is an open-source **AI Agent Platform** presented through an interactive 2D top-down pixel-art world. Agent execution, automation, and task completion are the primary product; the pixel-art world visualizes real backend agent activity while providing optional cozy exploration, gathering, crafting, quests, and progression.

> **Current Repository Stage:** **Phase 0 — Complete Architecture & Specification Suite** (Documentation & Blueprints).

---

## Core Principles

- **Agent-First, World-Powered:** AI agents and automation run in a Rust/Tokio/Axum backend (`SQLite WAL`); World View (`PixiJS`) is a one-way visual presentation and interaction layer.
- **Independent Control Dashboard:** Full platform management (`/dashboard`) is directly accessible without loading PixiJS or the 2D world.
- **No Progression Gating:** Player XP, levels, quests, and world survival never block or gate core AI agent capabilities.
- **Local & Self-Hosted Cloud Parity:** Runs natively on Windows/Linux or via Docker Compose with the same core architecture and security model.
- **Security by Default:** Backend-enforced `Restricted` / `Standard` / `Trusted` permission presets, parameter-bound human approvals, canonical workspace isolation, and secret redaction.

---

## Technology Stack

- **Backend:** Rust, Tokio, Axum (REST + WebSocket), Reqwest, Serde, SQLx + SQLite (WAL), `tracing`, Clap, Figment/TOML
- **Frontend:** Svelte 5, TypeScript, PixiJS (lazy-loaded 2D renderer)
- **Deployment:** Native local binary (Windows 11 / Linux / macOS) & Docker Compose

---

## Specification & Architecture Index

| Category | Document | Description |
|---|---|---|
| **Product & Features** | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md) | Master product foundation, 111 Agent + 42 World feature scope, roadmap, and rules |
| | [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md) | Complete inventory of all 153 features (`A1`–`M9`, `W1`–`W42`) |
| | [CRAFTORIA-FEATURE-SPECIFICATIONS.md](./CRAFTORIA-FEATURE-SPECIFICATIONS.md) | Detailed `FR-*`, `AC-*`, security constraints, and verification matrices |
| **Data & Contracts** | [CRAFTORIA-DATABASE-SCHEMA.md](./CRAFTORIA-DATABASE-SCHEMA.md) | Authoritative SQLite WAL schema (49 tables + `memories_fts`) |
| | [CRAFTORIA-API-CONTRACT.md](./CRAFTORIA-API-CONTRACT.md) | 105 REST endpoints (`Groups A–U`), OpenAI-compat `/v1/*`, Webhooks, & WebSocket protocol |
| **Security** | [CRAFTORIA-SECURITY-ARCHITECTURE.md](./CRAFTORIA-SECURITY-ARCHITECTURE.md) | Threat model, OpenClaw/Hermes benchmarks, AuthN/Z, approvals, sandbox, & secrets |
| **UI/UX & Frontend** | [CRAFTORIA-UI-UX-SPECIFICATION.md](./CRAFTORIA-UI-UX-SPECIFICATION.md) | World View, Quick Control, 5-group Dashboard, Map, Progression, & Design System |
| | [CRAFTORIA-FRONTEND-ARCHITECTURE.md](./CRAFTORIA-FRONTEND-ARCHITECTURE.md) | Svelte 5 runes state, lazy PixiJS lifecycle, API/WS clients, & 153-feature UI traceability |
| **System & Runtime** | [CRAFTORIA-TECHNICAL-ARCHITECTURE.md](./CRAFTORIA-TECHNICAL-ARCHITECTURE.md) | Rust modular monolith, 14 domains, SQLite concurrency, EventBus, & 15 ADRs |
| | [CRAFTORIA-AGENT-RUNTIME-DESIGN.md](./CRAFTORIA-AGENT-RUNTIME-DESIGN.md) | Autonomous loop, 9-state machine, context/memory, provider routing, & multi-agent orchestration |
| | [CRAFTORIA-AGENT-WORLD-INTEGRATION.md](./CRAFTORIA-AGENT-WORLD-INTEGRATION.md) | `WorldEventAdapter`, `world_agent_bindings`, deduplication, & privacy boundaries |
| **World & Content** | [CRAFTORIA-WORLD-GAME-DESIGN.md](./CRAFTORIA-WORLD-GAME-DESIGN.md) | Hybrid Open World, 8 biomes, 10 location types, casual survival, quests, & progression |
| | [CRAFTORIA-WORLD-SIMULATION-DESIGN.md](./CRAFTORIA-WORLD-SIMULATION-DESIGN.md) | Deterministic seed + `world_chunk_deltas`, chunk LRU, time/weather, & Rust/PixiJS boundary |
| | [CRAFTORIA-NPC-AND-CHARACTER-CATALOG.md](./CRAFTORIA-NPC-AND-CHARACTER-CATALOG.md) | 36 named NPCs, 10 reusable archetypes, schedules, & pixel-art asset specs |
| | [CRAFTORIA-WILDLIFE-AND-CREATURE-CATALOG.md](./CRAFTORIA-WILDLIFE-AND-CREATURE-CATALOG.md) | 9 domestic, 16 aquatic, 58 biome wildlife/fantasy species, 10 monsters, 4 elites, & 5 bosses |
| **QA & Deployment** | [CRAFTORIA-TESTING-STRATEGY.md](./CRAFTORIA-TESTING-STRATEGY.md) | 4-tier testing pyramid, 17 security suites, 20 E2E journeys, & low-end hardware targets |
| | [CRAFTORIA-DEPLOYMENT-SPECIFICATION.md](./CRAFTORIA-DEPLOYMENT-SPECIFICATION.md) | Local native & Docker Compose deployment, WAL backups, migrations, updates, & rollback |

---

## Status

All Phase 0 architecture, design, catalog, security, QA, and deployment specifications are complete and ready for Phase 1 implementation.
