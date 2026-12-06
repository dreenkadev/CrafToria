# QA-EF-INTEGRATION-PLAN.md

**Project:** CrafToria  
**Role:** Senior QA Engineer & Security Auditor (Independent, Read-Only Audit)  
**Date:** 2026-12-07  
**Baseline Reference:** `origin/main` (`06ae751`)

---

## 1. Current Repository Status

| Worktree | Path | Branch | HEAD Commit | Working Tree | Relation to `origin/main` (`06ae751`) |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **QA** | `~/craftoria-qa` | `integration` | `ef60a97` | Clean | Ancestor 1 commit di belakang merge commit PR #1 (`06ae751`); diff kode `origin/main..integration` kosong. |
| **Agent E** | `~/craftoria-db-e` | `db-agent-e` | `a621296` | Clean | 2 commit di depan `origin/main`: `ee87f54` (feat E1–E9) + `a621296` (remediation `file_scope`, shared per-parent concurrency limit, profile fallback). |
| **Agent F** | `~/craftoria-db-f` | `db-agent-f` | `ceefe46` | Clean | 2 commit di depan `origin/main`: `e076a6c` (feat F1–F9) + `ceefe46` (remediation `one_time` dispatch failure state, retry backoff, shared `require_scope`). |

### Status Tooling Lokal vs CI
- `rustfmt` (`cargo-fmt`) dan `clippy` (`cargo-clippy`, `clippy-driver`) **tidak terpasang di environment lokal**.
- Pemeriksaan format dan lint mengandalkan GitHub Actions workflow [`.github/workflows/rust-quality.yml`](.github/workflows/rust-quality.yml) (`cargo +1.94.1 fmt --all -- --check` dan `cargo +1.94.1 clippy --all-targets --locked -- -D warnings`) yang berjalan pada push ke `integration` dan PR ke `main`.

---

## 2. Baseline A–D Verification

Verifikasi dijalankan pada `~/craftoria-qa` (`integration` @ `ef60a97`) menggunakan `cargo test -j 2`:
- **Unit tests (`src/lib.rs`)**: **29 passed, 0 failed, 0 ignored**.
- **Integration tests (17 suite A–D)**: **63 passed, 0 failed, 0 ignored**:
  - `context_compaction_tests`: 4 passed
  - `integration_a_b_tests`: 2 passed
  - `integration_c_d_tests`: 4 passed
  - `memory_api_contract_tests`: 1 passed
  - `memory_concurrency_tests`: 1 passed
  - `memory_curation_isolation_tests`: 4 passed
  - `memory_persistence_tests`: 5 passed
  - `memory_search_tests`: 3 passed
  - `provider_router_fallback_tests`: 5 passed
  - `runtime_loop_tests`: 8 passed
  - `sessions_history_security_tests`: 1 passed
  - `skills_discovery_loading_tests`: 5 passed
  - `skills_lifecycle_api_cli_tests`: 4 passed
  - `skills_parser_validation_tests`: 4 passed
  - `streaming_ws_tests`: 2 passed
  - `tools_filesystem_terminal_process_tests`: 5 passed
  - `tools_web_browser_mcp_custom_tests`: 5 passed
- **Konsistensi Dokumentasi A–D**: Baseline A–D konsisten dengan spesifikasi dan seluruh kontrak migrasi `0001`–`0005`.
- **Verifikasi Independen Remediation E & F**:
  - `~/craftoria-db-e` (`a621296`): `multi_agent_e_tests` **12 passed, 0 failed** (termasuk `security_file_scope_enforces_all_write_tools_and_blocks_escapes` dan `remediation_delegate_parallel_shared_concurrency_cap_and_profile_fallback`).
  - `~/craftoria-db-f` (`ceefe46`): `automation_scheduling_tests` **11 passed, 0 failed** (termasuk `scheduled_job_disabled_target_never_completes_one_time_and_enforces_retry_backoff`).

---

## 3. E/F Integration Risk Map

Berdasarkan `git diff --name-only origin/main...HEAD` setelah commit remediation (`a621296` dan `ceefe46`), terdapat **13 file overlap** (bertambah dari 12 karena F menambahkan `require_scope` di `api/extractors.rs`) serta **1 tabrakan nomor migrasi**.

| File | Jenis Konflik | Risiko | Detail Tekstual & Semantik |
| :--- | :--- | :--- | :--- |
| `migrations/0006_category_*.sql` | **BLOCKER** (Filename & Version Collision) | **CRITICAL** | Kedua branch membuat versi `0006`: `0006_category_e_multi_agent.sql` vs `0006_category_f_automation.sql`. Tidak ada konflik nama tabel/kolom di dalamnya. |
| `crates/craftoria/src/agent/runtime/engine.rs` | Tekstual + **Semantik** | **HIGH** | E menambah `subagent_sem`, `spawn_subagent_worker`, `resolve_effective_profile`, cascade pause/cancel. F menambah `TaskOrigin`, argumen ke-8 `initial_in_loop_messages` pada `spawn_worker`, wait-loop `pause_task`, restore `TaskCheckpoint` di `resume_task`. |
| `crates/craftoria/src/agent/runtime/task_repo.rs` | Tekstual + **Semantik** | **HIGH** | E menyinkronkan `subagent_runs` di `transition_status` & `K6` orphan recovery. F menambah `TaskOrigin`, `TaskCheckpoint`, `create_task_in_tx`, serta reset/increment `scheduled_jobs.retry_count` di `transition_status`. |
| `crates/craftoria/src/api/agents.rs` | Tekstual + **Semantik (Security)** | **HIGH** | E menambah `require_scope` (`agents:read`/`agents:write`), pagination, `UpdateAgentExtendedInput`, dan `agent-roles` CRUD. F menambah `heartbeat_interval_sec` pada `CreateAgentBody`/`UpdateAgentBody` **tanpa** `require_scope`. |
| `crates/craftoria/src/api/extractors.rs` | Tekstual + **Semantik** | **MEDIUM** | Kedua branch menambahkan `pub async fn require_scope(...)` di lokasi yang sama, namun dengan `action` audit dan error code berbeda (E: `authz_denied` / `FORBIDDEN`; F: `api.scope_denied` / `INSUFFICIENT_SCOPE`). |
| `crates/craftoria/src/agent/domain.rs` | Tekstual + Semantik | **MEDIUM** | E menambah `allowed_tools_json` pada `AgentRoleRecord`, CRUD role, pagination, event/audit di `AgentRepository`. F menambah `heartbeat_interval_sec`, `last_heartbeat_at` pada `AgentRecord` dan `workflow_run_id`, `scheduled_job_id`, `causation_id`, `hook_depth` pada `TaskRecord`. |
| `crates/craftoria/src/lib.rs` | Tekstual (Additive) | **LOW** | E menambah `orchestrator: OrchestratorService` & `register_multi_agent_tools`. F menambah `automation: AutomationService`, `start_background_workers`, dan `automation.shutdown()` di `shutdown_tools()`. |
| `crates/craftoria/src/main.rs` | Tekstual + **Semantik** | **LOW** | E menambah `Commands::Agent`. F memanggil `state.automation.shutdown()` sebelum `state.db.shutdown()`. Arm `Commands::Agent` juga wajib memanggil `state.automation.shutdown()`. |
| `crates/craftoria/src/api/mod.rs` | Tekstual (Additive) | **LOW** | Penambahan route E (`/agent-roles`, `/tasks/{id}/subagents*`, `/tasks/{id}/delegate`, `/tasks/{id}/messages`) dan F (`/jobs*`, `/hooks*`, `/webhooks*`). |
| `crates/craftoria/src/api/ws.rs` | Tekstual (Additive) | **LOW** | Penambahan filter topic `subagent.*`, `subagents`, `agents` (E) dan `job.*`, `scheduler.*`, `heartbeat.*`, `automation` (F). |
| `crates/craftoria/src/api/health.rs` | Tekstual (Additive) | **LOW** | Penambahan `active_subagents` (E) dan `active_scheduled_jobs` (F) di `system_status`. |
| `crates/craftoria/src/core/config.rs` | Tekstual (Additive) | **LOW** | Penambahan field multi-agent pada `RuntimeConfig` (E) dan `AutomationConfig` (F). |
| `config/craftoria.default.toml` | Tekstual (Additive) | **LOW** | 3 key di `[runtime]` (E) vs blok `[automation]` (F). |
| `crates/craftoria/tests/integration_c_d_tests.rs` | Tekstual (Additive) | **LOW** | Keduanya melonggarkan assertion daftar migrasi `0001..0005` agar tidak gagal saat migrasi `0006+` ditambahkan. |

---

## 4. Migration Ordering Plan

1. **Pertahankan `0001`–`0005`** dari baseline `origin/main` tanpa modifikasi.
2. **Tetapkan `0006_category_e_multi_agent.sql`** sebagai migrasi ke-6 (alter `agent_roles`, seed `role_tester`/`role_reviewer`/`ag_main`/multi-agent tools, update `prof_restricted`/`prof_standard`, buat `agent_messages` dan index `subagent_runs`).
3. **Renumber migrasi F menjadi `0007_category_f_automation.sql`** (alter `tasks` tambah `checkpoint_json`/`causation_id`/`hook_depth`, index `scheduled_jobs`/`tasks`/`event_hooks`/`webhooks`, buat `webhook_deliveries`, `hook_executions`, `automation_idempotency_records`).
4. **Verifikasi kompatibilitas skema**:
   - Tidak ada kolom atau tabel yang saling menimpa antara `0006` (E) dan `0007` (F).
   - Uji upgrade berurutan: database yang sudah memiliki `0001`–`0005` (data A–D) harus dapat menjalankan `0006` + `0007` tanpa error, serta database baru (fresh) harus lulus semua migrasi `0001`–`0007`.

---

## 5. Semantic Conflict Resolution Plan

Urutan integrasi yang aman (dilakukan pada branch integrasi baru dari `origin/main`, tanpa mengubah branch E/F sebelum siap):

1. **Integrasikan `origin/main` ke `integration`** terlebih dahulu (fast-forward/sync agar setara `06ae751`).
2. **Merge Category E (`db-agent-e`) terlebih dahulu**, jalankan `cargo test` penuh sebagai checkpoint E.
3. **Merge Category F (`db-agent-f`) dengan resolusi manual terarah**:
   - **`migrations/`**: Rename `0006_category_f_automation.sql` -> `0007_category_f_automation.sql`.
   - **`api/extractors.rs`**: Gunakan satu definisi `require_scope`. Pastikan seluruh pemanggil di `api/agents.rs`, `api/tasks.rs`, dan `api/automation.rs` kompatibel dengan error code & audit action yang dipilih (rekomendasi: pertahankan `FORBIDDEN` atau `INSUFFICIENT_SCOPE` secara konsisten dan perbarui test yang memeriksa string tersebut jika ada).
   - **`api/agents.rs`**: Pertahankan implementasi E (`require_scope`, pagination, `UpdateAgentExtendedInput`, `agent-roles` CRUD) dan **sisipkan** dukungan `heartbeat_interval_sec` milik F ke `CreateAgentBody` + `UpdateAgentBody` (tetap di bawah `require_scope("agents:write")`).
   - **`agent/domain.rs`**: Gabungkan `AgentRecord` (tambah `heartbeat_interval_sec`, `last_heartbeat_at`), `TaskRecord` (tambah `workflow_run_id`, `scheduled_job_id`, `causation_id`, `hook_depth`), dan `AgentRoleRecord` (`allowed_tools_json` + CRUD).
   - **`agent/runtime/task_repo.rs`**: Gabungkan `CreateTaskRowInput` + `TaskOrigin` + `TaskCheckpoint` + `create_task_in_tx` (F) dengan sinkronisasi `subagent_runs` + `K6` orphan recovery (E). Pastikan `transition_status` menjalankan **keduanya**: sync `subagent_runs` (E7) dan update `scheduled_jobs.retry_count` (F8).
   - **`agent/runtime/engine.rs`**:
     - Gunakan signature `spawn_worker` 8-parameter milik F (`initial_in_loop_messages: Vec<ProviderMessage>`).
     - Perbarui `spawn_subagent_worker` (E) agar meneruskan `Vec::new()` sebagai argumen ke-8.
     - Pertahankan `submit_task_with_origin` dan `spawn_existing_task` (F).
     - Pada `pause_task`: gabungkan cascade pause ke `collect_descendant_task_ids` (E) **dan** polling tunggu `SteeringSignal::Pause` milik F.
     - Pada `resume_task`: pertahankan guard orphan `E9`/`K6` milik E + cascade resume, serta pemuatan `TaskCheckpoint` milik F.
   - **`lib.rs` & `main.rs`**: Gabungkan `orchestrator` + `register_multi_agent_tools` (E) dengan `automation` + `start_background_workers` (F), dan pastikan `Commands::Agent` di `main.rs` memanggil `state.automation.shutdown()` sebelum `state.db.shutdown()`.
   - **`api/mod.rs`, `api/ws.rs`, `api/health.rs`, `core/config.rs`, `config/craftoria.default.toml`, `integration_c_d_tests.rs`**: Gabungkan secara aditif.

---

## 6. QA Test Matrix (Post-Integration E + F)

| ID | Skenario Uji | Expected Result | Risiko | Kategori |
| :--- | :--- | :--- | :--- | :--- |
| **QA-01** | Delegasi subagent (`delegate_task` & `POST /tasks/{id}/delegate`), tunggu selesai, lalu cek `subagent_runs` & `task_events`. | Child task & `subagent_runs` tersinkronisasi (`CREATED`→`RUNNING`→`COMPLETED`), event `subagent.spawned`/`completed` terbit, parent menerima summary. | High | E1, E7 |
| **QA-02** | Subagent mencoba meminta `permission_profile_id` lebih luas dari parent atau role dengan `default_profile_id` lebih luas. | Request ditolak `403 PERMISSION_ESCALATION_DENIED` atau di-intersect ke profil efektif `<= parent` dan tercatat di `audit_logs`. | Critical | E1, E3, E4 |
| **QA-03** | Parent di-pause atau di-cancel saat memiliki 2 child subagent aktif (bertingkat). | Seluruh descendant task & `subagent_runs` ikut `PAUSED`/`CANCELLED` dalam SQLite dan child process dihentikan. | High | E7, E9 |
| **QA-04** | Subagent dengan `file_scope: ["src/allowed.rs"]` memanggil `write_file`, `edit_file`, `patch_file`, `move_file`, `delete_file` ke `src/forbidden.rs` dan path traversal `../`. | Seluruh 5 write tools ke file di luar `file_scope` ditolak secara deterministik oleh `ToolExecutor` dan tercatat `denied` di `tool_executions`. | Critical | E1, E3 |
| **QA-05** | `delegate_parallel` melebihi `max_concurrent_subagents` atau dipanggil paralel dari parent yang sama. | Concurrency dibatasi per-parent & global, hasil tetap diagregasi termasuk laporan kegagalan parsial. | Medium | E2, E8 |
| **QA-06** | CRUD `scheduled_jobs` (`POST/GET/PATCH/DELETE /api/v1/jobs`), pause (`status=paused`), dan resume (`status=active`). | Jadwal valid tersimpan dengan `next_run_at`; cron invalid ditolak `422`; job `paused` tidak dieksekusi saat tick; saat resume aktif kembali. | High | F1, F7, F9 |
| **QA-07** | `one_time` job dengan target valid vs target disabled vs target tidak ditemukan. | Target valid: berjalan 1x lalu `completed`. Target disabled/not found: **tetap `active` (tidak `completed`)**, `retry_count` bertambah, dan dijadwalkan backoff. | High | F2, F7, F8 |
| **QA-08** | Scheduled job gagal berulang kali melebihi `retry_max_attempts`. | Setelah mencapai batas retry, job berhenti retry / dinonaktifkan sesuai policy dan mencatat event/notifikasi error. | Medium | F8 |
| **QA-09** | Task berjalan dengan `TaskOrigin` (dari cron/webhook/hook), di-pause di tengah loop, lalu server restart dan task di-resume. | `TaskCheckpoint` (`checkpoint_json`) memulihkan `in_loop_messages` & metadata origin tanpa mengulang step yang sudah selesai. | High | F3, F7, F9 |
| **QA-10** | Panggil `GET/POST/PATCH/DELETE /api/v1/agents` dan `/api/v1/jobs` dengan token tanpa scope (`agents:*`, `automation:*`). | Ditolak `403` dan tercatat ke `audit_logs`. | Critical | E5, F1, I9 |
| **QA-11** | Jalankan CLI `craftoria agent ...` dan `craftoria serve` lalu kirim sinyal shutdown. | `state.automation.shutdown()` menghentikan background scheduler/hook listener dengan bersih sebelum `db.shutdown()`. | Medium | F3, F7 |
| **QA-12** | Migrasi database existing A–D (`0001`–`0005` berisi data) ke skema A–F (`0001`–`0007`), lalu jalankan health check & CRUD. | Semua migrasi `0001`–`0007` sukses (`success = 1`), data A–D utuh, fitur E & F berfungsi. | Critical | Migration |

---

## 7. Regression Test Requirements

Setelah merge E + F pada branch integrasi:
1. **Seluruh suite A–D (17 integration suites + unit tests)** wajib lulus tanpa regresi (`0 failed`).
2. **Seluruh suite E (`multi_agent_e_tests`, 12+ tests)** dan **suite F (`automation_scheduling_tests`, 11+ tests)** wajib lulus bersamaan dalam satu binary/workspace yang sama.
3. **Cross-feature E+F test baru** yang disarankan:
   - Scheduled job / webhook memicu task yang melakukan subagent delegation (`E1`) dan di-pause/resume (`F9`) — memverifikasi `TaskOrigin` + `TaskCheckpoint` + `subagent_runs` bekerja bersama.
   - `POST /api/v1/agents` dengan `heartbeat_interval_sec` menggunakan token tanpa `agents:write` harus ditolak `403`.
4. **CI Quality Gate (GitHub Actions)**: Karena `rustfmt` dan `clippy` tidak tersedia lokal, wajib memastikan workflow `.github/workflows/rust-quality.yml` (`cargo +1.94.1 fmt --all -- --check` dan `cargo +1.94.1 clippy --all-targets --locked -- -D warnings`) hijau setelah push ke branch `integration`.

---

## 8. Final Integration Checklist

- [ ] Sinkronkan `integration` dengan `origin/main` (`06ae751`).
- [ ] Merge `db-agent-e` (`a621296`) dan verifikasi test E.
- [ ] Merge `db-agent-f` (`ceefe46`) dengan resolusi konflik manual pada 13 file overlap.
- [ ] Renumber `0006_category_f_automation.sql` -> `0007_category_f_automation.sql`.
- [ ] Verifikasi `api/agents.rs` mempertahankan `require_scope` (E) + `heartbeat_interval_sec` (F).
- [ ] Verifikasi `api/extractors.rs` hanya memiliki satu `require_scope` yang konsisten di seluruh handler.
- [ ] Verifikasi `engine.rs` (`spawn_subagent_worker`, `pause_task`, `resume_task`) dan `task_repo.rs` (`transition_status`).
- [ ] Verifikasi `main.rs` memanggil `state.automation.shutdown()` pada semua command arm termasuk `Commands::Agent`.
- [ ] Jalankan `cargo test` penuh (unit + A–D + E + F) dan verifikasi `0 failed`.
- [ ] Jalankan GitHub Actions (`rustfmt` + `clippy`) dan pastikan hijau sebelum PR ke `main`.

---

## 9. Blocker dan Risiko yang Masih Terbuka

1. **BLOCKER (Aktif sebelum integrasi):** Tabrakan nomor migrasi `0006` antara `0006_category_e_multi_agent.sql` dan `0006_category_f_automation.sql`. Harus diselesaikan dengan renumbering ke `0007` saat integrasi.
2. **HIGH RISK (Aktif sebelum integrasi):** Resolusi konflik manual pada `engine.rs`, `task_repo.rs`, dan `api/agents.rs` berisiko menghilangkan fitur/otorisasi salah satu agent jika tidak di-merge secara semantik dan diuji ulang.
3. **MEDIUM RISK:** Perbedaan kontrak `require_scope` di `api/extractors.rs` (`FORBIDDEN` vs `INSUFFICIENT_SCOPE`, `authz_denied` vs `api.scope_denied`) perlu disatukan agar audit log dan test API konsisten.
4. **INFO (Environment):** `rustfmt` dan `clippy` tidak terpasang lokal; kepatuhan formatting & lint baru dapat terkonfirmasi setelah CI GitHub Actions berjalan.
