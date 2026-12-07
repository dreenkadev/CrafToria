# CRAFTORIA — TESTING STRATEGY & QUALITY ASSURANCE

## 1. Document Overview

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria Testing Strategy & Quality Assurance |
| **Version / Status** | v1.0 — Implementation-Ready QA Blueprint |
| **Date** | 26 November 2026 |
| **Reference Low-End Hardware** | Intel Core i3-1115G4, Intel UHD Integrated Graphics, ~8 GB RAM, Windows 11 (plus Linux & Docker) |
| **Source Documents** | All 13 prior Craftoria specs (`IMPLEMENTATION-REFERENCE` through `FRONTEND-ARCHITECTURE`) |

All thirteen required source documents were located and reviewed in full.

---

## 2. QA Principles

1. **Behavior Over Internals:** Test observable contracts, state persistence, and security boundaries.
2. **Verifiable Acceptance Criteria:** Every feature requires passing `AC-*` checks (`246` verification entries in `FEATURE-SPECIFICATIONS`).
3. **Agent Authority & Isolation:** Verify World Simulation never alters backend tasks and PixiJS crashes never stop Agent Runtime.
4. **Deterministic & Mock-Friendly:** Use fixed seeds, deterministic timestamps, and mock AI providers (no paid API calls required for CI).
5. **Low-End Hardware & Failure Recovery:** Explicitly test Intel UHD / 8 GB RAM budgets and crash/restart recovery.
6. **Honest Reporting:** Distinguish `Passed`, `Failed`, `Blocked`, `Skipped`, `Not Implemented`, and `Not Tested`—never treat skipped/blocked tests as passed.

---

## 3. Testing Pyramid

```mermaid
flowchart TB
    E2E["End-to-End & Deployment Tests (Playwright + Docker Compose) — Per Release / Nightly"]
    INT["Integration, Contract, Security & Failure-Injection Tests — Per PR"]
    COMP["Component & Domain Tests (Svelte Testing Library + Rust Domain) — Per Commit"]
    UNIT["Unit & Property Tests (cargo test + Vitest) — Every Save / PR"]

    UNIT --> COMP --> INT --> E2E
```

| Level | Scope & Purpose | Execution Frequency | Environment |
|---|---|---|---|
| **Unit & Property (`cargo test`, `vitest`)** | Pure logic: `I1`/`I2` rules, `I6` path math, `A4` budgets, `W10` seed determinism, `api.ts`/`ws.ts`. | Every commit / PR | In-memory (no network/DB) |
| **Component (Svelte Testing Library)** | 20 reusable UI primitives, `QuickControlPopup`, `ApprovalCard`, `DOMPurify` XSS. | Every PR | JSDOM / Happy-DOM |
| **Integration, DB & API Contract** | Axum `Router` + real SQLite WAL, `PRAGMA foreign_keys`, migrations, `H4` WS, `WorldEventAdapter`. | Every PR | Temp SQLite WAL + Mock Provider |
| **Security & Failure Injection** | 17 negative security suites (`SECURITY-ARCHITECTURE` Section 26), crash/restart `K6`, `SQLITE_BUSY`. | Per PR (fast) / Nightly (deep) | Isolated sandbox/temp dirs |
| **E2E, Performance & Accessibility** | 20 user journeys (Playwright), Intel UHD profiling, axe-core WCAG AA, Docker Compose. | Nightly / Release Gate | Full Rust + Svelte + Docker |

---

## 4. Rust Backend Testing (`cargo test`)

- **Core Coverage:** `agent/`, `providers/`, `tools/`, `skills/`, `memory/`, `automation/`, `workspace/`, `security/`, `storage/`, `events/`, `world/`, `progression/`.
- **Concurrency & Safety Focus:** Parallel `subagent_runs` (`E2`) vs. serialized SQLite writer (zero `SQLITE_BUSY` panics), `tokio::select!` cancellation safety (`M4` kills `D4` child process groups without orphan PIDs), `EventBus` lagged subscriber handling, and `F7` atomic scheduler transactions.

---

## 5. Agent Runtime Testing

Uses a deterministic **`MockProviderAdapter`** (scripted text deltas, tool calls, timeouts, `429` rate limits):
- **Scenarios:** Simple & multi-step requests, `M7` invalid tool args, `D3` tool failure, provider timeout + `A7` compatible-only fallback, `A5` compaction preserving raw `messages`, `B3`/`E3` memory isolation, `M4` live steering (`redirect`/`clarify`/`cancel`), `I3` approval pause/resume/deny, `E1`/`E2` parallel subagents with partial failure, `M6` DAG workflows, `M5` batches, `F1` cron jobs, and `K6` crash recovery (interrupted `RUNNING` tasks transition to `PAUSED`/`FAILED`, never `COMPLETED`).

---

## 6. World Simulation Testing

Uses fixed `world_seed` (e.g., `42`) and deterministic timestamps:
- **Coverage:** Coordinate/chunk math (`32×32`), `W1` locked biome boundaries (`AC-W1-001`), seamless unlocked transitions (`AC-W1-002`), `W10` seed reproducibility (`AC-W10-001`), chunk load/unload delta retention, `W16` AABB collision, `W15` A* reachability, `W11` 3-phase NPC schedules, `W25` day-night, `W9` 7 regional weathers, `W31` casual survival (`0 HP` Hub recovery with zero AI impact, `AC-W23-001`, `AC-W31-001`), `W17`–`W20`/`W26`–`W28`/`W36` gathering, mining, offline crop growth, crafting, `W24` Fog of War & `custom_map_pins`, and `W29`–`W30` progression.

---

## 7. Agent-World Integration Testing

```mermaid
flowchart LR
    MOCK_RT["Mock Agent Runtime Events"] --> WA["WorldEventAdapter"]
    WA --> BIND["Verify world_agent_bindings & quests"]
    WA --> WS_CHK["Verify Filtered world.* WS Frames (No Secrets)"]
    WA --> REPLAY["Replay Duplicate / Out-of-Order Events -> Assert Idempotency"]
```

- Verifies: `task.started` → `W38` working; `subagent.spawned` → `W13`; `task.failed` → red `×` (never `COMPLETED`, `AC-W39-001`); duplicate `event_id` dropped; out-of-order stale events ignored; WS reconnect restores exact snapshot (`GET /api/v1/world/bindings`); `W29` XP deduplicated by `reward_claimed_event_id` (`AC-W29-001`); PixiJS crash leaves Agent Runtime unaffected.

---

## 8. Svelte Frontend Testing

- **Checks:** Route guards (`401` → `/login`), `/dashboard` loads **zero PixiJS modules**, `QuickControlPopup` focus trap & `Escape`, Beginner vs. Advanced visibility preserving settings, `H2` `DOMPurify` XSS blocking (`<script>`, `onerror=`), offline/no-provider browsing (`AC-W8-001`), and `403`/reconnect banners.

---

## 9. PixiJS Testing

- **Checks:** Lazy `import()` lifecycle (`Unloaded` → `Initializing` → `Running` → `Paused` → `Disposed`), canvas resize, viewport tile culling (`AC-W35-001`), missing PNG fallback placeholder (`AC-W33-001`), `Reduced Motion` disabling decorative animations (`AC-W34-001`), WebGL `contextlost` / init failure triggering text-mode fallback, and zero texture/listener leaks across route switches.

---

## 10. Database Testing (`CRAFTORIA-DATABASE-SCHEMA.md`)

- **Checks:** All 49 tables + `memories_fts`, `PRAGMA foreign_keys = ON` (`ON DELETE RESTRICT` / `CASCADE` / `SET NULL`), `CHECK` constraints (`json_valid`, `0/1` booleans, enum values), forward SQLx migrations from prior versions, WAL concurrent read + serialized write stress test, and `M9` `VACUUM INTO` backup + `checksum_sha256` / `PRAGMA integrity_check;` restore (`AC-M9-001`, `AC-M9-002`).

---

## 11. API and WebSocket Contract Testing

```mermaid
flowchart LR
    REQ["Contract Test Suite (105 REST + WS)"] --> VAL["Validate Status Codes (200/202/400/401/403/409/422/429)"]
    VAL --> IDEM["Verify Idempotency-Key & 409 Double-Decide"]
    VAL --> WS_C["Verify WS Auth (4401), 6 Client Frames & Server Event Schemas"]
```

- Verifies all 105 REST endpoints (`Groups A–U`) and `GET /api/v1/ws` frames against `CRAFTORIA-API-CONTRACT.md` so frontend TypeScript types and Axum DTOs never drift.

---

## 12. Security Testing (`CRAFTORIA-SECURITY-ARCHITECTURE.md`)

```mermaid
flowchart TB
    S1["Automated Negative Tests: AuthN (401), AuthZ (403), Brute Force (429), WS 4401"]
    S2["Automated Boundary Tests: I6 ../ & Symlink Escapes, D3 env_clear(), SSRF & DNS Rebinding"]
    S3["Automated Injection & Leak Tests: I10 Prompt Injection, H2 XSS, I4 Redaction in Logs/M9 Backups"]
    S4["Manual Security Review: Third-Party Plugins (L1), MCP Trust (D7), Docker Container Hardening"]
```

- Covers all **17 security test categories** from `CRAFTORIA-SECURITY-ARCHITECTURE.md` Section 26 (44 dedicated `AC-*` security tests in `FEATURE-SPECIFICATIONS`). All tests run against local fixtures—never against unauthorized external targets.

---

## 13. Performance Testing (Reference: Core i3-1115G4 / Intel UHD / ~8 GB RAM / Win 11)

| Metric | `PROPOSED` Target | Test Type |
|---|---|---|
| `/dashboard` Initial JS (no PixiJS) | `< 250 KiB` gzipped; `< 150 MiB` RAM | Bundle & Memory Profile |
| World View (`/`) Frame Rate & RAM | `30–60 FPS`; `< 400 MiB` RAM | PixiJS Profiler on Intel UHD |
| API p95 Latency (Local REST) | `< 50 ms` (excluding LLM provider) | Load Test (`10–20` req/s) |
| WS Event Delivery Latency | `< 100 ms` (`approval.requested` immediate) | Integration Benchmark |
| Soak Test (8h Continuous) | Zero unbounded RAM growth / SQLite lockups | Nightly Soak |

---

## 14. Reliability and Failure Injection

```mermaid
flowchart LR
    INJ["Failure Injector"] --> F1["Kill Backend Mid-Task -> Assert K6 PAUSED/FAILED Recovery"]
    INJ --> F2["Drop WS & Suspend Browser -> Assert Reconnect Snapshot Sync"]
    INJ --> F3["Inject Provider 503/Timeout -> Assert A7 Fallback / F8 Retry"]
    INJ --> F4["Simulate WebGL Loss -> Assert Text Fallback & Uninterrupted Agents"]
```

---

## 15. End-to-End Testing (20 Mandatory User Journeys)

All 20 journeys from Section 16 of the assignment (1. First launch, 2. Beginner onboarding, 3. Advanced config, 4. Connect provider, 5. Simple task, 6. Multi-step task, 7. Approve `I3` action, 8. Delegate subagents, 9. Monitor in World View, 10. Monitor in Dashboard, 11. WS disconnect/reconnect, 12. Backend restart mid-task, 13. Scheduled `F1` cron, 14. Custom map pin, 15. Complete quest, 16. Switch Beginner/Advanced, 17. Offline/no provider, 18. PixiJS failure recovery, 19. Local mode, 20. Docker Compose mode) are automated in Playwright against a local/Docker test harness with `MockProviderAdapter`, capturing screenshots, console logs, and SQLite state assertions.

---

## 16. Cross-Platform Testing

- **Windows 11:** NTFS path canonicalization (`\\?\`, case-insensitivity), Job Object `D4` process-group kill, Windows Credential Manager (`I4`), Edge/Chrome/Firefox.
- **Linux (Ubuntu/Debian):** `0600`/`0700` file perms, POSIX symlinks, `killpg`, Secret Service, Docker Compose non-root volume ownership.
- **macOS (where supported):** Best-effort smoke suite on CI/dev.

---

## 17. Accessibility Testing

- Automated `axe-core` WCAG 2.1 AA scans on all Dashboard routes, Quick Control, and Modals + manual keyboard-only walkthrough (`Tab`, `Ctrl+K`, `Ctrl+.`, `Escape`), screen reader ARIA checks, `prefers-reduced-motion`, and `200%` browser zoom verification.

---

## 18. Test Data and Mocking

- Deterministic UUIDs, fixed ISO-8601 clocks, fixed `world_seed = 42`, `MockProviderAdapter`, `MockMcpServer`, temp SQLite WAL per test (`tempfile::TempDir`), and zero real secrets in fixtures.

---

## 19. CI Quality Gates

```mermaid
flowchart LR
    PR["PR Trigger"] --> FMT["1-3. fmt, clippy, tsc --noEmit"]
    FMT --> FAST["4-7. Unit, Component, Integration, Contract"]
    FAST --> SEC["8-9. Security Negative Suite + Build"]
    SEC -->|Blocks Merge| MERGE["Merge to Main"]
    MERGE --> NIGHT["10-12. E2E (20 Journeys), Perf (Intel UHD), Docker -> Release Gate"]
```

- **Blocks Merge:** Formatting, `clippy`, TypeScript check, Unit, Component, Integration, Contract, Fast Security, Build.
- **Blocks Release:** Full 20 E2E journeys, 17 Security suites, `M9` Backup/Restore, Docker Compose persistence, Accessibility, and Intel UHD performance validation.

---

## 20. Feature Traceability (All 153 Features)

| Feature Range | Acceptance Criteria Refs | Primary Test Levels | Automation & Release Gate |
|---|---|---|---|
| **A1–A10** (Agent Core) | `AC-A1-*` .. `AC-A10-*` | Unit, Integration (`MockProvider`), E2E #5, #6, #12 | Automated; **Release Blocker** |
| **B1–B6** (Memory) | `AC-B1-*` .. `AC-B6-*` | Unit, SQLite FTS5 Integration, Isolation Security | Automated; **Release Blocker** (`B3`/`B6`) |
| **C1–C6** (Skills) | `AC-C1-*` .. `AC-C6-*` | Unit (`C1`/`C6` parser), Integration (`I3` gate) | Automated; **Release Blocker** (`C6`) |
| **D1–D11** (Tools & MCP) | `AC-D1-*` .. `AC-D11-*` | Unit, Integration, Security (`env_clear`, SSRF, `D7` trust) | Automated; **Release Blocker** |
| **E1–E9** (Multi-Agent) | `AC-E1-*` .. `AC-E9-*` | Concurrency Integration, Security (`E1 <= parent`), E2E #8 | Automated; **Release Blocker** |
| **F1–F9** (Automation) | `AC-F1-*` .. `AC-F9-*` | Integration (Scheduler txn, `F4` loop depth, `F5` HMAC), E2E #13 | Automated; **Release Blocker** (`F7`) |
| **G1–G8** (Workspace) | `AC-G1-*` .. `AC-G8-*` | Integration (`G7`/`G8`), Security (`I6` traversal/symlink) | Automated; **Release Blocker** (`I6`, `G8`) |
| **H1–H10** (Comms & UI) | `AC-H1-*` .. `AC-H10-*` | Component, WS Contract (`4401`), XSS, E2E #11 | Automated; **Release Blocker** (`H3`, `H4`, `H10`) |
| **I1–I10** (Security) | `AC-I1-*` .. `AC-I10-*` | 17 Negative Security Suites (44 `AC-*` tests), E2E #7 | Automated + Manual Review; **Release Blocker** |
| **J1–J7** (Multimodal) | `AC-J1-*` .. `AC-J7-*` | Integration (size/type validation, `MockProvider`) | Automated; **P2 Gate** |
| **K1–K9** (Observability) | `AC-K1-*` .. `AC-K9-*` | Integration (`I4` redaction, `K6` recovery, `K8` `/health`) | Automated; **Release Blocker** (`K6`, `K8`) |
| **L1–L7** (Extensibility) | `AC-L1-*` .. `AC-L7-*` | Integration (`L1` isolation, `L3` OpenAI API, `L5` Figment) | Automated; **Release Blocker** (`L3`, `L5`) |
| **M1–M9** (Advanced Cap.) | `AC-M1-*` .. `AC-M9-*` | Integration (`M1` `I3`, `M4` cancel, `M6` DAG, `M9` backup) | Automated; **Release Blocker** (`M4`, `M9`) |
| **W1–W42** (World Features) | `AC-W1-*` .. `AC-W42-*` | Unit (`W10`, `W15`, `W16`), Integration (`W24`, `W29`, `W31`, `W36`, `W38`–`W42`), PixiJS, E2E #9, #14, #15, #18 | Automated + Intel UHD Perf; **Release Blocker** (`W1`, `W8`, `W24`, `W29`–`W32`, `W38`–`W42`) |

*(Features not yet implemented in early phases are tracked as `Not Implemented` / `Pending` until their Phase exit criteria are reached.)*

---

## 21. Bug Management

- **Severity Levels:**
  - `S0 (Blocker)`: Security bypass (`I1`–`I10`), data loss/corruption, `M9` restore failure, unrecoverable crash.
  - `S1 (Critical)`: Core agent loop failure, `K6` recovery failure, broken `/dashboard`, World View blocking agent execution.
  - `S2 (Major)`: Non-critical UI glitch, performance dip below target, single biome/quest bug.
  - `S3 (Minor)`: Cosmetic pixel misalignment, copy typo.
- **Reporting Statuses:** `Passed`, `Failed`, `Blocked`, `Skipped`, `Not Implemented`, `Not Tested` (skipped/blocked never count as passed). Every bug requires exact repro steps, `correlation_id`, logs (`K2`), and regression test before closure.

---

## 22. Release Validation

```mermaid
flowchart LR
    G1["100% P1 AC-* Passed"] --> G2["17 Security Suites Passed"]
    G2 --> G3["DB Migrations & M9 Backup/Restore Verified"]
    G3 --> G4["K6 Crash Recovery & Agent-World Sync Verified"]
    G4 --> G5["Intel UHD Perf + Win11/Linux/Docker E2E Passed"]
    G5 --> REL["Release Approved"]
```

- **Release Blockers:** Any open `S0`/`S1` bug, failing security test, unverified migration/backup, or World View failure impacting Agent Runtime.

---

## 23. Risks and Limitations

1. **Mock Provider Divergence from Real Cloud APIs:** Mitigated by keeping optional manual/scheduled smoke tests against real providers (explicitly gated).
2. **PixiJS Headless CI WebGL Differences:** Mitigated by running Playwright WebGL checks with SwiftShader in CI plus manual validation on physical Intel UHD hardware.

---

## 24. Unresolved Decisions

- `OD-QA-1`: Exact CI matrix split between per-PR fast E2E smoke tests and nightly full 20-journey Playwright suite.
- `OD-QA-2`: Exact soak-test duration (`8h` vs `24h`) for release candidates.
- `OD-QA-3`: Automated visual regression threshold (pixel-diff tolerance) for PixiJS scenes.

---

## 25. Implementation Readiness Checklist

- [x] All 13 required source documents reviewed.
- [x] 4-tier Testing Pyramid, `MockProviderAdapter`, and 20 E2E user journeys defined.
- [x] All 17 security suites (`SECURITY-ARCHITECTURE`), 153 features (`FEATURE-CATALOG`), and Intel Core i3-1115G4 / Intel UHD / 8 GB RAM targets covered.
- [x] CI quality gates and release-blocking criteria defined.
- [ ] Resolve `OD-QA-1` through `OD-QA-3` during Phase 1 CI setup.
