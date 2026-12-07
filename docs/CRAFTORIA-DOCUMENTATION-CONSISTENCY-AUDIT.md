# CRAFTORIA — DOCUMENTATION CONSISTENCY AUDIT

## 1. Executive Summary

| Field | Value |
|---|---|
| **Product** | Craftoria (`U World. U Agents. U Quests.`) |
| **Audit Scope** | Read-only consistency, completeness, and implementation-readiness audit of all **18** specification/catalog documents + `README.md` |
| **Audit Date** | 26 November 2026 |
| **Overall Readiness Assessment** | **Ready with Conditions** |
| **Findings Summary** | **0 Critical**, **3 High**, **8 Medium**, **2 Low** (13 total findings) |

Craftoria's 19-file documentation suite is remarkably coherent in product identity, Rust/Svelte/PixiJS/SQLite technology stack, domain separation (Agent Runtime vs. World Simulation), and 153-feature coverage (`111` Agent + `42` World). No **Critical** architectural contradictions block starting Phase 1–2 implementation. However, **3 High** findings (Phase 2 vs. Phase 5 security sequencing, Docker `I5` sandboxing scope, and Cloud `I4` secret vault selection) and **8 Medium** schema/contract/testing/naming gaps must be resolved before or during early implementation phases.

---

## 2. Audit Scope and Methodology

- **Read-Only Guarantee:** Zero existing documents were modified, renamed, or deleted; zero application code was written.
- **Evidence Standard:** Every finding cites exact source documents, sections, or line numbers. Proposals and `OPEN DECISION` items are explicitly distinguished from approved requirements.

---

## 3. Document Inventory and Availability

All **18 target documents** plus **`README.md`** were present in the repository and inspected:

| # | Category | Document | Size (Bytes) | Status |
|---:|---|---|---:|---|
| 1 | Foundation | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md) | 34,273 | Present |
| 2 | Foundation | [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md) | 169,107 | Present |
| 3 | P0 Core | [CRAFTORIA-FEATURE-SPECIFICATIONS.md](./CRAFTORIA-FEATURE-SPECIFICATIONS.md) | 397,210 | Present |
| 4 | P0 Core | [CRAFTORIA-DATABASE-SCHEMA.md](./CRAFTORIA-DATABASE-SCHEMA.md) | 88,041 | Present |
| 5 | P0 Core | [CRAFTORIA-API-CONTRACT.md](./CRAFTORIA-API-CONTRACT.md) | 120,421 | Present |
| 6 | P0 Core | [CRAFTORIA-SECURITY-ARCHITECTURE.md](./CRAFTORIA-SECURITY-ARCHITECTURE.md) | 76,288 | Present |
| 7 | P1 Design | [CRAFTORIA-UI-UX-SPECIFICATION.md](./CRAFTORIA-UI-UX-SPECIFICATION.md) | 61,904 | Present |
| 8 | P1 Design | [CRAFTORIA-WORLD-GAME-DESIGN.md](./CRAFTORIA-WORLD-GAME-DESIGN.md) | 55,614 | Present |
| 9 | P1 Design | [CRAFTORIA-ASSET-PRODUCTION-SPECIFICATION.md](./CRAFTORIA-ASSET-PRODUCTION-SPECIFICATION.md) | 20,320 | Present |
| 10 | P1 Design | [CRAFTORIA-TECHNICAL-ARCHITECTURE.md](./CRAFTORIA-TECHNICAL-ARCHITECTURE.md) | 43,806 | Present |
| 11 | P1 Design | [CRAFTORIA-AGENT-RUNTIME-DESIGN.md](./CRAFTORIA-AGENT-RUNTIME-DESIGN.md) | 28,451 | Present |
| 12 | P1 Design | [CRAFTORIA-WORLD-SIMULATION-DESIGN.md](./CRAFTORIA-WORLD-SIMULATION-DESIGN.md) | 28,634 | Present |
| 13 | P1 Design | [CRAFTORIA-AGENT-WORLD-INTEGRATION.md](./CRAFTORIA-AGENT-WORLD-INTEGRATION.md) | 22,881 | Present |
| 14 | P1 Design | [CRAFTORIA-FRONTEND-ARCHITECTURE.md](./CRAFTORIA-FRONTEND-ARCHITECTURE.md) | 24,031 | Present |
| 15 | P1 Design | [CRAFTORIA-TESTING-STRATEGY.md](./CRAFTORIA-TESTING-STRATEGY.md) | 16,366 | Present |
| 16 | P1 Design | [CRAFTORIA-DEPLOYMENT-SPECIFICATION.md](./CRAFTORIA-DEPLOYMENT-SPECIFICATION.md) | 13,066 | Present |
| 17 | Catalog | [CRAFTORIA-NPC-AND-CHARACTER-CATALOG.md](./CRAFTORIA-NPC-AND-CHARACTER-CATALOG.md) | 43,849 | Present |
| 18 | Catalog | [CRAFTORIA-WILDLIFE-AND-CREATURE-CATALOG.md](./CRAFTORIA-WILDLIFE-AND-CREATURE-CATALOG.md) | 24,064 | Present |
| 19 | Root | [README.md](./README.md) | 4,796 | Present |

---

## 4. Product Foundation Consistency

All 19 files consistently preserve all 10 product principles:
- **Agent-first, world-powered:** Confirmed in `IMPLEMENTATION-REFERENCE` (1.2), `TECHNICAL-ARCHITECTURE` (2), `WORLD-GAME-DESIGN` (2), `README.md`.
- **Backend truth & decoupled World/Survival:** Confirmed across `AGENT-RUNTIME-DESIGN`, `WORLD-SIMULATION-DESIGN`, `AGENT-WORLD-INTEGRATION` (`AC-W23-001`, `AC-W30-001`, `AC-W32-001`).
- **Independent Control Dashboard & Offline Navigation:** Confirmed in `UI-UX-SPECIFICATION` (4, 17), `FRONTEND-ARCHITECTURE` (5, 7), `DEPLOYMENT-SPECIFICATION` (6).
- **Single-user/private hybrid deployment (Local + Cloud):** Confirmed across `SECURITY-ARCHITECTURE`, `DATABASE-SCHEMA` (L53), and `DEPLOYMENT-SPECIFICATION`.

No contradictions found against the 10 core product principles.

---

## 5. Feature Inventory Audit

- **111 Agent Features (`A1`–`M9`) & 42 World Features (`W1`–`W42`) = 153 Features:**
  - Verified zero missing, duplicate, or renamed features across `FEATURE-CATALOG`, `FEATURE-SPECIFICATIONS` (333 `FR-*`, 185 `AC-*`, 246 verification checks), `UI-UX-SPECIFICATION` (Section 19), `TECHNICAL-ARCHITECTURE` (Section 25), `FRONTEND-ARCHITECTURE` (Section 23), and `TESTING-STRATEGY` (Section 20).
  - `AGENT-RUNTIME-DESIGN` (Section 23) traces all 111 Agent Features; `WORLD-SIMULATION-DESIGN` (Section 25) traces all 42 World Features.
  - **Gap Noted:** `IMPLEMENTATION-REFERENCE` Section 11 roadmap sequencing conflicts with `FEATURE-SPECIFICATIONS` Section 15.2 on when `I1`–`I4`/`I6` must be active (`FIND-03`).

---

## 6. Architecture and Technical Consistency

- **Stack Consistency:** Rust, Tokio, Axum, Reqwest, Serde, SQLx/SQLite WAL, `tracing`, Clap, Figment/TOML, Svelte 5, TypeScript, PixiJS, Docker Compose are used identically across all technical docs.
- **Modular Monolith & Acyclic Dependencies:** `TECHNICAL-ARCHITECTURE` (Sections 4, 7, 8) enforces strict domain ownership; `world/` and `progression/` are forbidden from writing `agent/` or `security/` tables.
- **Lazy PixiJS & Fallback:** Confirmed in `UI-UX-SPECIFICATION` (16), `FRONTEND-ARCHITECTURE` (7), and `TESTING-STRATEGY` (9).
- **SQLite Concurrency:** Addressed via WAL mode + read pool + single serialized writer queue (`TECHNICAL-ARCHITECTURE` Section 10.1).

---

## 7. Database / API / Event Contract Audit

- **49 Core Tables + `memories_fts`** in `DATABASE-SCHEMA` align cleanly with the **105 REST endpoints (`Groups A–U`)** and WebSocket protocol in `API-CONTRACT`.
- **Identified Mismatches:**
  - `FIND-04`: `custom_map_pins` lacks dedicated `icon`/`color`/`group` columns requested by `UI-UX-SPECIFICATION` / `WORLD-GAME-DESIGN`.
  - `FIND-05`: `IMPLEMENTATION-REFERENCE` Section 5.2 refers to `inventory`, `achievements`, `tool_registry`, `settings`, `backups` vs. actual DDL names `inventory_items`, `player_progression.achievements_json`, `tools`, `app_settings`, `backup_records` (`FIND-12`).
  - `FIND-06`: `API-CONTRACT` Section 13.3 heading states `(38 Types)` while listing 48 domain events.
  - `FIND-08`: `DATABASE-SCHEMA` lacks an `assets` / `asset_generation_jobs` table and `approvals.action_type` lacks `'asset_import'` for the new `ASSET-PRODUCTION-SPECIFICATION`.

---

## 8. Security Audit

- `SECURITY-ARCHITECTURE` (benchmarking OpenClaw & Hermes Agent) aligns with `API-CONTRACT`, `AGENT-RUNTIME-DESIGN`, `FRONTEND-ARCHITECTURE`, and `DEPLOYMENT-SPECIFICATION`:
  - Backend-authoritative `I8`/`I9`, `Prohibited > Deny > Allow`, parameter-bound `I3` approvals, `I6` canonical path checks, `I4` `env_clear()` & redaction, post-DNS SSRF checks, and `I10` delimiting are consistent.
- **Identified Gaps:** `FIND-01` (Docker `I5` sandbox worker vs. single-container), `FIND-02` (Cloud `I4` encrypted vault), `FIND-03` (Phase 2 vs. Phase 5 security sequencing), `FIND-07` (Preset naming `Restricted`/`Standard`/`Trusted` vs. `Read-Only`/`Standard`/`Full-Supervised`), `FIND-11` (`OD-SEC-1`, `OD-SEC-2`, `OD-SEC-5`).

---

## 9. UI/UX and World Design Audit

- World View (`/`) default opening, compact Quick Control Popup, independent 5-group Control Dashboard (`/dashboard`), Minimap + Full Map, Beginner/Advanced modes, 8 biomes, 10 location types, 24-min day-night, 7 regional weathers, no seasons, and casual survival are 100% consistent across `UI-UX-SPECIFICATION`, `WORLD-GAME-DESIGN`, `WORLD-SIMULATION-DESIGN`, `AGENT-WORLD-INTEGRATION`, and `FRONTEND-ARCHITECTURE`.
- **Pending Lock:** `FIND-10` (`32×32` vs `16×16` base tile size).

---

## 10. NPC and Character Catalog Audit

- `CRAFTORIA-NPC-AND-CHARACTER-CATALOG.md` specifies **36 Named NPCs** (Hub 7, Village 9, Town 12, Outpost 4, Wandering 4) + **10 Generic Archetypes** across 12 categories, 3-phase schedules, `world_entities` persistence, and `~288` sprite files across Phases 1–3.
- Cross-references to `WILDLIFE-AND-CREATURE-CATALOG` (`npc_rancher`, `npc_fisher`, `npc_ranger`, `npc_bounty_hunter`) and `W14` Guild (`npc_guild_master`) are consistent.
- **Pending Lock:** `OD-NPC-1` (`48×48` vs `64×64` portrait size), `OD-NPC-2` (`npc_courier` inter-biome travel).

---

## 11. Wildlife and Creature Catalog Audit

- `CRAFTORIA-WILDLIFE-AND-CREATURE-CATALOG.md` specifies **102 species** across Phases 1–3: **9 Domestic**, **16 Aquatic Fish**, **58 Biome Wildlife/Fantasy** across all 8 biomes, **10 Hostile Monsters**, **4 Elites**, and **5 Optional Bosses** (`Swamp`, `Desert`, `Snowfield`, `Enchanted Forest`, `Volcanic`—keeping Meadow/Forest/Coast boss-free per `WORLD-GAME-DESIGN` 4.1).
- Ecological placement (Mountain/Rock goats on slopes, Bats in caves/night, Fireflies nocturnal, Wolves wild vs. Dogs domestic) is coherent.
- **Pending Proposals (`OD-CRE-1`–`OD-CRE-3`):** Horse mounting, pet following, and fishing minigame accessibility toggle are clearly marked `PROPOSED`.

---

## 12. AI-Driven Asset Production Audit

- `CRAFTORIA-ASSET-PRODUCTION-SPECIFICATION.md` covers all 7 categories (`A`–`G`), original generation from scratch, Master References, provider-independent `ImageGenAdapter` (Gemini `Nano Banana` + OpenAI-compatible + custom with capability negotiation), `I4` key handling, deterministic nearest-neighbor post-processing, 12 technical + 9 visual QA checks, quarantine, frame-by-frame spritesheet packing, mandatory `I3` developer approval, and Phases 0–7.
- **Identified Gaps:**
  - `FIND-08`: No `assets` / `asset_generation_jobs` SQLite table or `'asset_import'` in `approvals.action_type` yet in `DATABASE-SCHEMA.md`.
  - `FIND-09`: `TESTING-STRATEGY.md` lacks explicit automated tests for the AI image post-processor and QA/quarantine pipeline.

---

## 13. Testing and Quality Audit

- `CRAFTORIA-TESTING-STRATEGY.md` covers the 4-tier pyramid, `MockProviderAdapter`, 20 E2E journeys, 17 security suites, Intel Core i3-1115G4 / Intel UHD / ~8 GB RAM benchmarks, Windows 11/Linux/Docker testing, WCAG AA accessibility, and 153-feature traceability.
- **Gap:** `FIND-09` (written prior to `ASSET-PRODUCTION-SPECIFICATION.md`, so asset-pipeline tests need to be added).

---

## 14. Deployment Audit

- `CRAFTORIA-DEPLOYMENT-SPECIFICATION.md` aligns with `IMPLEMENTATION-REFERENCE` Section 12 and `SECURITY-ARCHITECTURE` Sections 24–25: native local install (Windows 11/Linux/macOS without Docker), 2-service Docker Compose (`craftoria` + TLS reverse proxy, no Kubernetes, no Docker socket), `VACUUM INTO` WAL-safe backups (`M9`), forward migrations, rollback, and data-preserving uninstallation. No undocumented hosted SaaS dependencies.

---

## 15. Traceability Matrix

| Feature Group | Specification | Architecture | Database | API / Event | Security | UI | Testing | Status |
|---|---|---|---|---|---|---|---|---|
| **A1–A10** (Agent Core) | Complete | Complete | Complete | Complete | Complete | Complete | Complete | **Complete** |
| **B1–B6** (Memory) | Complete | Complete | Complete | Complete | Complete | Complete | Complete | **Complete** |
| **C1–C6, M1** (Skills) | Complete | Complete | Complete | Complete | Complete | Complete | Complete | **Complete** |
| **D1–D11** (Tools & MCP) | Complete | Complete | Complete | Complete | Partial (`I5`) | Complete | Complete | **Partial** (`FIND-01`) |
| **E1–E9** (Multi-Agent) | Complete | Complete | Complete | Complete | Complete | Complete | Complete | **Complete** |
| **F1–F9** (Automation) | Complete | Complete | Complete | Complete | Complete | Complete | Complete | **Complete** |
| **G1–G8** (Workspace) | Complete | Complete | Complete | Complete | Complete | Complete | Complete | **Complete** |
| **H1–H10** (Comms & WS) | Complete | Complete | Complete | Partial (`FIND-06`) | Partial (`OD-SEC-1`) | Complete | Complete | **Partial** |
| **I1–I10** (Security) | Partial (`FIND-07`) | Complete | Complete | Complete | Partial (`FIND-01/02`) | Partial (`FIND-07`) | Complete | **Partial** |
| **J1–J7** (Multimodal & `J3`) | Complete | Complete | Partial (`FIND-08`) | Complete | Complete | Complete | Partial (`FIND-09`) | **Partial** |
| **K1–K9** (Observability) | Complete | Complete | Complete | Complete | Complete | Complete | Complete | **Complete** |
| **L1–L7** (Extensibility) | Complete | Complete | Complete | Complete | Partial (`OD-SEC-5`) | Complete | Complete | **Partial** |
| **M2–M9** (Workflows/Backup) | Complete | Complete | Complete | Complete | Partial (`FIND-02`) | Complete | Complete | **Partial** |
| **W1–W42** (World & Sim) | Complete | Complete | Partial (`FIND-04/05`) | Complete | Complete | Partial (`FIND-10`) | Complete | **Partial** |

---

## 16. Findings and Severity Summary

**Counts:** **0 Critical** | **3 High** | **8 Medium** | **2 Low** (**13 Total**)

### High Findings
1. **`FIND-01` — Unresolved Docker `I5` Sandbox Isolation Mechanism** (`High`, *Security Gap / Unresolved Decision*)
   - *Affected:* `FEATURE-CATALOG` (L3602), `FEATURE-SPECIFICATIONS` (L4240), `SECURITY-ARCHITECTURE` (17, 28), `TECHNICAL-ARCHITECTURE` (28).
   - *Explanation & Impact:* Whether single-container Docker MVP uses restricted host child processes, Linux `bubblewrap`/seccomp, or a dedicated sandbox worker container is `OPEN DECISION`. Impacts `D3`/`D8`/`L1` blast radius in Cloud VPS mode.
   - *Remediation:* Lock Phase 5 worker container or `bubblewrap` policy before exposing untrusted plugins/custom tools in Cloud mode; document Phase 2 baseline as restricted child + `I3`.
2. **`FIND-02` — Unresolved Cloud `I4` Encrypted Secret Vault & `M9` Secret Export** (`High`, *Security Gap / Unresolved Decision*)
   - *Affected:* `DATABASE-SCHEMA` (L1237, L1282, L1305), `SECURITY-ARCHITECTURE` (20, 28), `DEPLOYMENT-SPECIFICATION` (23).
   - *Explanation & Impact:* Local uses OS keychain, but Docker Cloud's `encrypted_vault` vs. `/run/secrets` + `env_ref` and optional encrypted `M9` secret export remain `OPEN DECISION`.
   - *Remediation:* Standardize Docker Cloud MVP on `/run/secrets` + `env_ref` with optional master-key vault in Phase 8.
3. **`FIND-03` — Phase 2 vs. Phase 5 Security Implementation Sequencing Contradiction** (`High`, *Contradiction*)
   - *Affected:* `IMPLEMENTATION-REFERENCE` (Section 11, L1232) vs. `FEATURE-SPECIFICATIONS` (Section 15.2, L8923), `SECURITY-ARCHITECTURE` (29).
   - *Explanation & Impact:* `IMPLEMENTATION-REFERENCE` lists "Security expansion" in Phase 5, whereas `A3` Tool Calling lands in Phase 2. Implementing Phase 2 without `I1`–`I4`/`I6` would violate *Default Deny*.
   - *Remediation:* Treat `FEATURE-SPECIFICATIONS` L8923 & `SECURITY-ARCHITECTURE` Section 29 as authoritative: ship baseline `I1`–`I4`/`I6`/`I7` in Phase 2.

### Medium Findings
4. **`FIND-04` — `custom_map_pins` Missing Icon/Color/Group Columns** (`Medium`, *Data/API Mismatch*) — `UI-UX-SPECIFICATION` (8.2) & `WORLD-GAME-DESIGN` (24, `OD-WLD-3`) vs. `DATABASE-SCHEMA` (L978–988). *Remediation:* Add `metadata_json` or `icon`/`color` columns to `custom_map_pins` in Phase 3 migration.
5. **`FIND-05` — Conceptual vs. DDL Entity Names (`inventory` vs `inventory_items`, `achievements`)** (`Medium`, *Data/API Mismatch*) — `IMPLEMENTATION-REFERENCE` (5.2 L434) vs. `DATABASE-SCHEMA` (`inventory_items`, `player_progression.achievements_json`). *Remediation:* Use `DATABASE-SCHEMA` exact DDL names in code.
6. **`FIND-06` — `API-CONTRACT` Section 13.3 Heading Count Mismatch (`38 Types` vs 48 Listed)** (`Medium`, *Documentation Quality Issue*) — `API-CONTRACT` (L1806). *Remediation:* Update heading count during next contract edit.
7. **`FIND-07` — Permission Preset Naming (`Restricted/Standard/Trusted` vs `Read-Only/Standard/Full-Supervised`)** (`Medium`, *Contradiction*) — `FEATURE-SPECIFICATIONS` (L4012) vs. `SECURITY-ARCHITECTURE` (12) & `UI-UX-SPECIFICATION` (7.1). *Remediation:* Lock `Restricted`, `Standard`, `Trusted` as canonical UI labels (`OD-SEC-6`).
8. **`FIND-08` — Asset Production Pipeline Lacks `assets` Table & `'asset_import'` Approval Type** (`Medium`, *Missing Specification / Data Gap*) — `ASSET-PRODUCTION-SPECIFICATION` (10) vs. `DATABASE-SCHEMA` (L742). *Remediation:* Add `assets` / `asset_generation_jobs` table and `'asset_import'` enum value before implementing the asset pipeline.
9. **`FIND-09` — `TESTING-STRATEGY` Missing Asset Pipeline Test Coverage** (`Medium`, *Testing Gap*) — `TESTING-STRATEGY` vs. `ASSET-PRODUCTION-SPECIFICATION` (8–11). *Remediation:* Append asset post-processing, QA, and quarantine tests to `TESTING-STRATEGY` before Phase 1 asset generation.
10. **`FIND-10` — Unresolved Base Tile (`32×32` vs `16×16`) & Portrait (`48×48` vs `64×64`) Dimensions** (`Medium`, *Unresolved Decision*) — `IMPLEMENTATION-REF` (15), `UI-UX-SPEC`, `WORLD-GAME-DESIGN`, `NPC-CATALOG`, `ASSET-SPEC`. *Remediation:* Lock via Phase 1–3 prototype benchmark on 1080p & Intel UHD before Phase 1 batch asset generation.
11. **`FIND-11` — Unresolved Localhost Auth UX, Session TTL & Plugin Signing** (`Medium`, *Unresolved Decision*) — `OD-SEC-1`, `OD-SEC-2`, `OD-SEC-5` across `API-CONTRACT`, `SECURITY-ARCHITECTURE`, `UI-UX-SPECIFICATION`. *Remediation:* Lock `OD-SEC-1`/`2` in Phase 1 and `OD-SEC-5` before Phase 5.

### Low Findings
12. **`FIND-12` — Minor Table Name Aliases (`tool_registry`/`settings`/`backups`)** (`Low`, *Documentation Quality Issue*) — `IMPLEMENTATION-REFERENCE` (5.2) vs. `DATABASE-SCHEMA` (`tools`, `app_settings`, `backup_records`).
13. **`FIND-13` — Unspecified Non-Auth Rate Limits & `Idempotency-Key` TTL** (`Low`, *Unresolved Decision*) — `API-CONTRACT` (L2037–2038).

---

## 17. Implementation Readiness Assessment

| # | Category | Status | Evidence & Major Gaps | Blocking Issues | Recommended Next Action |
|---:|---|---|---|---|---|
| 1 | **Product Definition** | **Ready** | Consistent across all 19 files + `README.md`. | None | Proceed |
| 2 | **Feature Completeness** | **Ready** | 111 Agent + 42 World = 153 features fully specified (`333 FR-*`, `185 AC-*`). | None | Proceed |
| 3 | **Agent Architecture** | **Ready with Conditions** | Loop, 9-state machine, context, routing, orchestration, recovery defined; `OD-RT-1`–`4` tunable. | `FIND-03` (Phase 2 security) | Enforce `I1`–`I4`/`I6` in Phase 2 |
| 4 | **World Architecture** | **Ready with Conditions** | 8 biomes, 10 locations, seed + `world_chunk_deltas`, casual survival defined. | `FIND-10` (tile size) | Lock `32×32` via prototype |
| 5 | **Agent-World Integration** | **Ready** | `WorldEventAdapter`, `world_agent_bindings`, deduplication, reconnect snapshot defined. | None | Proceed |
| 6 | **Database & API** | **Ready with Conditions** | 49 tables + `memories_fts`, 105 REST + WS aligned; minor mismatches (`FIND-04`..`08`). | None for Phase 1–2 | Patch `custom_map_pins` & `assets` in Phase 3 |
| 7 | **Security** | **Ready with Conditions** | Strong OpenClaw/Hermes-benchmarked model; `FIND-01`, `FIND-02`, `FIND-03`, `FIND-07`, `FIND-11`. | `FIND-03` (Phase 2 gate) | Lock `OD-SEC-1/2/3/4/6` |
| 8 | **UI/UX & Frontend** | **Ready** | Svelte 5, lazy PixiJS, 5-group Dashboard, Quick Control, 20 components, Beginner/Advanced. | `FIND-07` (preset labels) | Standardize `Restricted/Standard/Trusted` |
| 9 | **NPC & Creature Systems** | **Ready** | 36 named NPCs, 10 archetypes, 102 creature species cross-referenced cleanly. | `FIND-10` (portrait/tile size) | Lock `48×48` portrait in Phase 1 |
| 10 | **Asset Production** | **Ready with Conditions** | Full AI-driven pipeline, QA, staging, `I3` approval; needs DB `assets` table (`FIND-08`). | `FIND-08`, `FIND-09` | Add `assets` table & QA tests |
| 11 | **Testing** | **Ready with Conditions** | 4-tier pyramid, 20 E2E journeys, 17 security suites, Intel UHD targets; needs asset tests (`FIND-09`). | None for Phase 1 | Add asset pipeline tests |
| 12 | **Deployment** | **Ready with Conditions** | Local native + 2-service Docker Compose + `VACUUM INTO` backups; `FIND-02` cloud vault open. | `FIND-02` before Phase 8 | Lock `/run/secrets` + `env_ref` |

**Overall Readiness Verdict:** **Ready with Conditions** — Phase 1 (Technical Foundation) and Phase 2 (Agent Core + baseline Security) can begin immediately once `FIND-03` (Phase 2 security gate) and `FIND-07` (preset naming) are acknowledged as binding.

---

## 18. Remediation Roadmap

| Task ID | Priority | Description | Affected Document(s) | Reason / Expected Outcome |
|---|---|---|---|---|
| **REM-01** | **P0** | Lock Phase 2 security baseline (`I1`–`I4`, `I6`, `I7`) as mandatory before `A3` Tool Calling (`FIND-03`). | `IMPLEMENTATION-REFERENCE` (11) | Prevents unguarded tool execution in Phase 2 |
| **REM-02** | **P0** | Standardize permission preset names to `Restricted`, `Standard`, `Trusted` (`FIND-07`). | `FEATURE-SPECIFICATIONS` (L4012) | Eliminates UI/Security label drift |
| **REM-03** | **P1** | Lock `OD-SEC-1` (Localhost auth UX) & `OD-SEC-2` (session TTL) before Phase 1 Auth (`FIND-11`). | `SECURITY-ARCH`, `API-CONTRACT` | Enables clean `/login` & `auth_sessions` implementation |
| **REM-04** | **P1** | Lock `OD-UX-1` (`32×32 px` tile) & `OD-NPC-1` (`48×48 px` portrait) via Phase 1–3 prototype (`FIND-10`). | `WORLD-GAME-DESIGN`, `NPC-CATALOG`, `ASSET-SPEC` | Unblocks Phase 1 AI asset generation |
| **REM-05** | **P1** | Add `metadata_json` (or `icon`/`color`) to `custom_map_pins` and add `assets` table + `'asset_import'` approval type (`FIND-04`, `FIND-08`). | `DATABASE-SCHEMA` | Aligns SQLite DDL with Map UI & Asset Pipeline |
| **REM-06** | **P1** | Lock Docker `I5` sandbox mechanism (`FIND-01`) & Cloud `I4` secret vault (`FIND-02`) before Phase 5/8. | `SECURITY-ARCH`, `DEPLOYMENT-SPEC` | Secures untrusted plugin/shell & VPS deployments |
| **REM-07** | **P2** | Add AI asset post-processing, QA, and quarantine tests to `TESTING-STRATEGY` (`FIND-09`). | `TESTING-STRATEGY` | Ensures automated QA for generated assets |
| **REM-08** | **P2** | Reconcile `API-CONTRACT` Section 13.3 `(38 Types)` heading (`FIND-06`), rate limits/TTL (`FIND-13`), & `IMPLEMENTATION-REFERENCE` 5.2 aliases (`FIND-05`, `FIND-12`). | `API-CONTRACT`, `IMPLEMENTATION-REF` | Eliminates minor doc-to-code confusion |

---

## 19. Unresolved Decisions

All open decisions across the 19 documents are consolidated into 6 active decision groups:
1. **Security & Auth (`OD-SEC-1`..`8`):** Localhost `127.0.0.1` login UX, session TTL, Docker cloud secret vault, Docker `I5` sandbox worker, plugin runtime/Ed25519 signing, rate-limit/idempotency TTLs, pending approval TTL.
2. **Visual & World Prototype (`OD-UX-1`..`2`, `OD-WLD-1`..`5`, `OD-SIM-1`..`4`):** `32×32` vs `16×16` tile size, `48×48` vs `64×64` portrait size, `/map` & `/progression` route vs overlay, `custom_map_pins` icon/color metadata, soft vs no durability, `10 Hz` vs adaptive world tick.
3. **Runtime Tuning (`OD-RT-1`..`4`, `OD-INT-1`..`3`):** Max reasoning iterations (`25`), delegation depth (`3`), subagent concurrency (`4`), `A5` compaction threshold (`75%`), `W13` linger duration, `20 Hz` WS coalescing.
4. **Asset Pipeline (`OD-AST-1`..`3`):** Default image-gen provider (`Gemini Nano Banana` vs OpenAI/Flux), localized inpaint vs full-frame regeneration.
5. **Gameplay Optionality (`OD-CRE-1`..`3`):** Horse mounting, pet following, fishing minigame accessibility toggle.
6. **Deployment & QA (`OD-DEP-1`..`3`, `OD-QA-1`..`3`):** Windows installer format, release signing tool, CI E2E/soak cadence.

---

## 20. Final Recommendation

**Proceed to Phase 1 (Technical Foundation) and Phase 2 (Agent Core)** immediately using `CRAFTORIA-TECHNICAL-ARCHITECTURE.md`, `CRAFTORIA-DATABASE-SCHEMA.md`, `CRAFTORIA-API-CONTRACT.md`, `CRAFTORIA-SECURITY-ARCHITECTURE.md`, `CRAFTORIA-AGENT-RUNTIME-DESIGN.md`, and `CRAFTORIA-FRONTEND-ARCHITECTURE.md` as the engineering blueprint—while executing `REM-01` through `REM-06` in parallel at the start of their respective phases.
