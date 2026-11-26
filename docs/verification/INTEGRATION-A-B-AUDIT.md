# Craftoria Integration Audit — Categories A & B

**Status:** `QA VERIFIED — READY FOR STAGING / COMMIT` (pending `cargo fmt` / `cargo clippy` on a toolchain with `rustfmt` and `clippy` installed)

---

## 1. Audit Date and Commit Hashes

- **Audit Date:** 2026-11-27
- **Repository:** `/home/dreenkadev/craftoria-qa` (`origin`: `git@github.com:dreenkadev/CrafToria.git`)
- **Merge Base (`main`):** `d6cc1df3b4ab0e0e1d0967caba2da4543b81362a`
- **Integration `HEAD`:** `1620b12` — `chore(integration): merge origin/db-agent-a (Category A)` (Category A tip: `b74ba94`)
- **Active `MERGE_HEAD`:** `505431b` — `test(memory): add persistence, FTS5 search, curation/isolation, concurrency, and API contract tests` (Category B, `origin/db-agent-b`)
- **Git State:** Active merge preserved in working tree; 16 `AA` paths resolved in working tree and awaiting staging authorization.

---

## 2. Verification & QA Gate Matrix

| Gate | Command | Result | Notes |
|---|---|---|---|
| Formatting | `cargo fmt --check` | **BLOCKED** | `rustfmt` unavailable for host Rust 1.94.1 (`rustup` not installed). |
| Compilation | `cargo check --all-targets --locked` | **PASS** | Exited `0` in `4.35s`. |
| Linting | `cargo clippy --all-targets --locked` | **BLOCKED** | `clippy` unavailable for host Rust 1.94.1 (`rustup` not installed; no `clippy` apt package). |
| Binary CLI | `cargo run --locked -- --help` | **PASS** | Exited `0`; built `target/debug/craftoria` (`serve`, `init-auth`, `help`). |
| Complete Test Suite | `cargo test --locked` | **PASS (54/54)** | All 11 test binaries/suites passed (`54 passed; 0 failed; 0 ignored`), including `api::tests::memory_http_bridge_enforces_authenticated_principal_scopes`. |
| Clean DB Migrations | `migrations/0001`–`0003` via `Database::connect` & `SqliteStorage::connect` | **PASS** | Verified across all integration tests using fresh `TempDir` SQLite DBs. |
| Restart Persistence | `ac_b1_001_persistent_memory_survives_backend_restart`, `ac_a9_001_and_ac_a10_001_sessions_and_offline_history_survive_restart` | **PASS** | Verified in `memory_persistence_tests` and `sessions_history_security_tests`. |
| FTS5 Search | `memory_search_tests` (3 tests) | **PASS** | Scoped ranking, tag filtering, expiry, adversarial FTS5 sanitization, cursor pagination. |
| Curation & Isolation | `memory_curation_isolation_tests` (4 tests) | **PASS** | Update, supersede, deduplication, delete, subagent isolation, untrusted-origin guard. |
| Concurrency | `memory_concurrency_tests` (1 test) | **PASS** | Concurrent readers + serialized writers without `SQLITE_BUSY`. |
| API Contracts | `memory_api_contract_tests` (1 test), `runtime_loop_tests`, `streaming_ws_tests` | **PASS** | AuthN/AuthZ, idempotency, Group G REST envelopes, events, WS streaming. |
| Security Behavior | `integration_a_b_tests::security_fixes_*`, `context_compaction_tests::ac_i4_001_*`, unit tests | **PASS** | Subagent supersede guard, tag secret redaction, `untrusted_origin`, WS delta redaction, path guard, fail-closed permissions. |
| A + B Integration | `integration_a_b_tests::integrated_runtime_retrieves_scoped_memories_and_records_session_notes_via_http_and_adapter` | **PASS** | End-to-end HTTP `/api/v1/memories` -> `MemoryService` -> `MemoryPortAdapter` -> `AgentRuntimeEngine` / `ContextManager` + workspace isolation. |

---

## 3. Detailed `cargo test --locked` Breakdown

1. `src/lib.rs` (unit tests): **18 passed, 0 failed** (includes `api::tests::memory_http_bridge_enforces_authenticated_principal_scopes`)
2. `src/main.rs` (unit tests): **0 tests**
3. `tests/context_compaction_tests.rs`: **4 passed, 0 failed**
4. `tests/integration_a_b_tests.rs`: **2 passed, 0 failed**
5. `tests/memory_api_contract_tests.rs`: **1 passed, 0 failed**
6. `tests/memory_concurrency_tests.rs`: **1 passed, 0 failed**
7. `tests/memory_curation_isolation_tests.rs`: **4 passed, 0 failed**
8. `tests/memory_persistence_tests.rs`: **5 passed, 0 failed**
9. `tests/memory_search_tests.rs`: **3 passed, 0 failed**
10. `tests/provider_router_fallback_tests.rs`: **5 passed, 0 failed**
11. `tests/runtime_loop_tests.rs`: **8 passed, 0 failed**
12. `tests/sessions_history_security_tests.rs`: **1 passed, 0 failed**
13. `tests/streaming_ws_tests.rs`: **2 passed, 0 failed**
14. Doc-tests: **0 tests**

**Total:** `54 passed; 0 failed; 0 ignored`

---

## 4. Conflicts Resolved & Integration Changes Verified

- **Manifests & `.gitignore`:** `.gitignore`, `Cargo.toml`, `Cargo.lock`, `crates/craftoria/Cargo.toml` — merged A and B dependencies (`http = "1.5"`, `sqlx` `"json"` feature).
- **Crate Root (`crates/craftoria/src/lib.rs`):** Preserved all Category A `AppState` services and `K6` recovery; wired `MemoryService` (`SqliteStorage::from_database`) and `MemoryPortAdapter` into `CraftoriaPorts::memory`.
- **Core, Events, Security, Storage:**
  - `core/mod.rs`, `core/error.rs`, `core/ids.rs`: Preserved A error/ID APIs and added B's `ErrorDetail`, `CraftoriaError::Storage`, `validation_field`, and timestamp/UUID helpers.
  - `events/mod.rs`, `events/bus.rs`: Preserved A's `EventEnvelope` (`SourceDomain`, `aggregate_id`), `StreamFrame`, and streaming broadcast channels; `memory/service.rs` updated to pass `SourceDomain::Infra`.
  - `security/mod.rs`, `security/redaction.rs`: Preserved A's `auth`, `permissions`, `approvals`, `audit`, `path_guard`, `prompt_guard`, `SecretStore` and merged B's `caller` (`CallerContext`) and expanded `SecretRedactor`.
  - `storage/mod.rs`, `storage/sqlite.rs`: Preserved A's `Database`, `WriteTx`, `outbox`, `MIGRATOR` and merged B's `SqliteStorage` (`Shared` + `Standalone`).
- **Migrations:** `migrations/0001_initial_schema.sql` (`PRAGMA foreign_keys = ON;`), `0002_seed_builtins.sql` (A), and `0003_memories_fts_triggers_and_curation.sql` (renumbered from B's `0002_*`).
- **API & Runtime–Memory Bridge:**
  - `crates/craftoria/src/api/mod.rs` & `api/memory.rs`: Wired Group G `/api/v1/memories` and `/api/v1/memories/{id}` via `forward_memory_route` (`AuthUser` + `RequestContext` -> `CallerContext::owner(principal.user_id, principal.scopes)` -> `MemoryRouter`), mapping actual authenticated principal scopes without elevating read-only or restricted principals, and adapted `CraftoriaError::Unauthorized(String)`.
  - `crates/craftoria/src/memory/adapter.rs`: Implements `contracts::memory::MemoryPort` over `MemoryService`.
  - `crates/craftoria/src/agent/runtime/engine.rs` & `streaming.rs`: Added `SecretRedactor` to `StreamCoordinator::spawn_forwarder` to scrub `StreamFrame::TextDelta` in flight.
  - `crates/craftoria/src/memory/service.rs`: Enforces supersede record ownership, tag secret redaction, `untrusted_origin` downgrade on writes, and graceful degradation on `CraftoriaError::Database(_)`.

---

## 5. Remaining Gaps & Next Steps

1. **Toolchain Gaps (`PARTIAL`):**
   - Active toolchain is Debian/Parrot system package `rustc 1.94.1+dfsg1-1~bpo13+3` (`/usr/bin/rustc`, `/usr/bin/cargo`), not `rustup`.
   - `rustup` is not installed (`~/.rustup` and `~/.cargo/bin` absent), `clippy` has no matching apt package (`N: Unable to locate package clippy`), and `rustfmt` is not installed (apt only offers `1.85.1` or `1.96.1`, not matching `1.94.1`).
   - Run `cargo fmt --check` and `cargo clippy --all-targets --locked` in a `rustup` environment with matching `1.94.1` `rustfmt` and `clippy` components before final push if required by CI.
2. **Git Next Steps (awaiting authorization):** Stage the 16 resolved unmerged files, integration edits, `memory/adapter.rs`, `tests/integration_a_b_tests.rs`, and this audit report, then complete the merge commit on `integration`.
