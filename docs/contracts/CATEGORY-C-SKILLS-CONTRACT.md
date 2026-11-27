# Craftoria Category C — Skills System Integration Contract

**Owning Scope:** Category C (`C1`–`C6`) on branch `db-agent-c`  
**Modules:** `crates/craftoria/src/skills/` (`frontmatter`, `model`, `parser`, `validator`, `repository`, `discovery`, `loader`, `service`, `adapter`, `tools`, `cli`), `crates/craftoria/src/api/skills.rs`, `migrations/0004_skills_fts_and_indexes.sql`

---

## 1. Domain Responsibilities & Boundaries

| Capability | Module | Responsibility & Boundary |
|---|---|---|
| `C1` `SKILL.md` Standard | `skills/frontmatter.rs`, `skills/parser.rs` | Line-aware strict YAML frontmatter parser + UTF-8 markdown body extraction + symlink-safe resource scan (`references/`, `scripts/`, `assets/`). |
| `C6` Skill Validation | `skills/validator.rs` | Validates `SKILL.md` schema, SemVer, `D1` tool existence, `Prohibited` / `High`-risk permissions (`I1`–`I3`), skill dependencies/cycles, `I4` secret hygiene, and `I10` override warnings. |
| `C4` Skill Discovery | `skills/discovery.rs`, `skills/repository.rs` | SQLite FTS5 (`skills_fts`) BM25 search + metadata filtering; `discover_for_agent` restricts strictly to `enabled=1`, `validation_status='valid'`, `approval_status='approved'`, and `I1`/`I2` profile compatibility. |
| `C2` Dynamic Loading & `C3` Progressive Disclosure | `skills/loader.rs`, `skills/adapter.rs` | Tier 1 concise index (`skill_id`, `name`, capped `description`) upfront; Tier 2 (`SKILL.md` body + safe resource index) on explicit load/command/trigger; Tier 3 (`references/`/`scripts/`) on demand with canonical path containment (`I6`); auto-unloads task scope on task finish. |
| `C5` Installation, Management & Custom Skills | `skills/service.rs`, `api/skills.rs`, `skills/cli.rs` | Manages disk lifecycle under `AppConfig::effective_skills_dir()`, Group H REST endpoints (`/api/v1/skills*`), `M1` pending `I3` approval staging (`enabled=0` default), atomic updates preserving prior valid version on validation failure, and `L4` CLI `craftoria skill ...`. |

**Separation from Agent Runtime:**
- `agent/` never parses `SKILL.md`, searches `skills_fts`, or reads files from `skills/`; it interacts strictly through `contracts::skills::SkillPort` (`SkillPortAdapter`) and `tools/` coordination handlers (`skill_discover`, `skill_load`, `skill_unload`, `skill_read_resource`).

---

## 2. Shared Integration Touchpoints (A / B Compatibility)

1. **`contracts::skills::SkillPort`** (`crates/craftoria/src/contracts/skills.rs`):
   - Preserves existing `list_skill_summaries` and `load_relevant_skills` signatures.
   - Adds default-implemented `load_relevant_skills_for_context(agent_id, session_id, task_id, prompt, max_skills)` and `unload_task_skills(task_id)` so `ContextManager` (`A4`) and `AgentRuntimeEngine` (`A1`) scope dynamic loads to `(session_id, task_id)` and unload task-scoped skills on completion/failure/cancellation without breaking `NoopSkillPort` or existing doubles.
2. **`security::approvals::ApprovalService::decide`** (`crates/craftoria/src/security/approvals.rs`):
   - Handles `action_type = 'skill_activation'` inside the single-writer approval transaction, verifying `skills.validation_status == 'valid'` before transitioning `skills.approval_status` and `skills.enabled`.
3. **`migrations/0004_skills_fts_and_indexes.sql`**:
   - Additive-only migration creating `idx_skills_discovery`, `idx_skills_source_type`, `skills_fts` + FTS5 triggers, `skill_idempotency_records`, and registering read-only low-risk `skill_discover`, `skill_load`, `skill_unload`, `skill_read_resource` tools in `tools` without modifying existing `0001`–`0003` tables or `permission_profiles` rows.

---

## 3. HTTP Group H Endpoints (`CRAFTORIA-API-CONTRACT.md` §8.H)

- `GET /api/v1/skills` (`skills:read`) — Filter (`enabled`, `validation_status`, `approval_status`, `source_type`, `category`, `tag`, `required_tool`, `agent_id`, `q`, `limit`).
- `GET /api/v1/skills/{id}` (`skills:read`) — Inspect metadata, validation findings, resource entries, and redacted `SKILL.md`.
- `POST /api/v1/skills` (`skills:write`, `Idempotency-Key`) — Parse (`C1`), validate (`C6`), persist files + DB row with `enabled=false, approval_status='pending'`, stage `I3` approval + `skill.proposed` for `self_learned`/`task_id`.
- `PATCH /api/v1/skills/{id}` (`skills:write`) — Update `SKILL.md` (preserving prior valid version on failure; resetting approval on permission elevation) or enable/disable (enforcing `validation_status='valid'` and `I3`/permission confirmation).
- `POST /api/v1/skills/{id}/validate` (`skills:write`) — Re-validate `SKILL.md` and `D1` tool references on demand.
- `DELETE /api/v1/skills/{id}` (`skills:write`) — Remove non-builtin skill and managed folder (`409 CANNOT_DELETE_BUILTIN` for builtins).
