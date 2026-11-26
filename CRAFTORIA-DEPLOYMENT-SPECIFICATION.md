# CRAFTORIA — DEPLOYMENT, INSTALLATION & UPDATE SPECIFICATION

## 1. Document Overview

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria Deployment, Installation & Update Specification |
| **Version / Status** | v1.0 — Implementation-Ready Deployment Specification |
| **Date** | 26 November 2026 |
| **Modes** | Local Desktop/CLI (Windows 11, Linux, macOS) & Self-Hosted Cloud (Docker Compose) |
| **Source Documents** | All 14 prior Craftoria specs (`IMPLEMENTATION-REFERENCE` through `TESTING-STRATEGY`) |

All fourteen required source documents were located and reviewed in full.

---

## 2. Deployment Principles

1. **Web App Architecture:** Rust (Tokio/Axum) backend + Svelte 5/TS/PixiJS frontend + SQLite WAL database.
2. **Dual Mode Parity:** Local installation (without Docker) and Self-Hosted Cloud (Docker Compose) run the exact same binary, schema, API, and security engine.
3. **No Kubernetes / No SaaS:** Docker Compose is the primary cloud orchestration; Kubernetes is out of scope for MVP.
4. **Always-On Cloud Independence:** Cloud VPS deployments run 24/7 even when the user's laptop is offline.
5. **Data Ownership & Safety:** Persistent data survives updates; uninstallation never silently deletes user databases, workspaces, or backups.

---

## 3. Deployment Architecture

### A. Local Deployment

```mermaid
flowchart LR
    B["Local Browser (127.0.0.1)"] -->|HTTP / WS| C["craftoria Binary (127.0.0.1:PORT)"]
    C --> DB["SQLite WAL (%LOCALAPPDATA% / ~/.local/share/craftoria)"]
    C --> WS["User Workspaces"]
    C --> KEY["OS Keychain (I4)"]
    C -->|Optional| LOC_AI["Local Ollama"]
    C -->|Optional| CLD_AI["Cloud Providers"]
```

### B. Self-Hosted Cloud Deployment (Docker Compose)

```mermaid
flowchart LR
    U["Remote Browser / CLI"] -->|HTTPS / WSS| RP["Reverse Proxy (Caddy / Nginx — TLS 1.2+)"]
    RP -->|Internal Bridge| APP["craftoria Container (Non-Root)"]
    APP --> V1["Volume: /data (SQLite WAL + Backups)"]
    APP --> V2["Volume: /workspaces"]
    APP --> V3["Volume: /config & /skills"]
    APP --> SEC["Env / Docker Secrets (/run/secrets)"]
```

---

## 4. Docker Architecture

```mermaid
flowchart TB
    COMPOSE["compose.yaml (2 Services Max)"]
    COMPOSE --> PROXY["reverse-proxy (Caddy/Nginx: 80/443 -> craftoria:8080)"]
    COMPOSE --> APP["craftoria (Multi-Stage Rust + Svelte Distroless/Debian-Slim, Non-Root UID 10001)"]
    APP --> VOL["Named/Bind Volumes: craftoria_data, craftoria_workspaces, craftoria_backups"]
```

- **Multi-Stage Build:** Stage 1 builds Svelte 5 static assets (`apps/web/`); Stage 2 compiles release Rust binary (`crates/craftoria/`) embedding or bundling static assets; Stage 3 copies binary + assets into minimal non-root runtime image (`debian:bookworm-slim` or `distroless`, `USER 10001:10001`).
- **Container Hardening:** `read_only: false` only for mounted volumes (`/data`, `/workspaces`, `/tmp`), `cap_drop: [ALL]`, `restart: unless-stopped`, `HEALTHCHECK` polling `GET /health` (`K8`), `SIGTERM` graceful shutdown (`stop_grace_period: 30s`).
- **No Docker Socket Exposure:** Never mount `/var/run/docker.sock` into the main Craftoria container by default.

---

## 5. Local Installation

```mermaid
flowchart LR
    DL["Download Archive / Installer (Win11 / Linux / macOS)"] --> VER["Verify SHA-256 Checksum"]
    VER --> PLACE["Install Binary + Static Assets (No Admin / No Android Studio / No Docker Required)"]
    PLACE --> INIT["First Launch Initializes Data & Config Dirs"]
    INIT --> OPEN["Open Browser at http://127.0.0.1:<port>"]
```

- **Windows 11:** Portable `.zip` or lightweight MSI/NSIS user-scope installer (`%LOCALAPPDATA%\Programs\craftoria`), zero heavy runtime prerequisites.
- **Linux:** `.tar.gz` binary tarball (musl or glibc) or `.deb`/AppImage placing binary in `~/.local/bin/craftoria` or `/usr/local/bin/craftoria`, data in `~/.local/share/craftoria` (`0700`/`0600` perms).
- **macOS:** `.tar.gz` / Homebrew formula (best-effort support).

---

## 6. First-Run Experience

```mermaid
flowchart LR
    BOOT["First Launch"] --> DB["Create SQLite WAL + Run Migrations"]
    DB --> CONF["Generate Default craftoria.toml"]
    CONF --> AUTH{"Cloud / Non-Loopback?"}
    AUTH -->|Yes| OWNER["Mandatory Owner Password Setup (Argon2id)"]
    AUTH -->|No (127.0.0.1)| LOCAL["Initialize Local Owner (OD-SEC-1)"]
    OWNER & LOCAL --> WORLD["Launch World View (/) — Works Without AI Provider"]
```

- Users can immediately open World View, explore the Hub (`W8`), and access `/dashboard` settings **before** configuring any AI provider (`AC-W8-001`).

---

## 7. Configuration Management (`L5`)

```mermaid
flowchart LR
    D["1. Compiled Defaults"] --> T["2. config/craftoria.toml"]
    T --> E["3. CRAFTORIA_* Env Vars"]
    E --> C["4. CLI Flags (Clap)"]
    C --> V["5. Strict Schema Validation (Figment)"]
```

- **Separation:** Non-sensitive settings (`TOML` / `app_settings`) vs. secrets (`I4` OS keychain in Local; Docker `/run/secrets` or host env in Cloud). Invalid config fails startup cleanly with actionable error messages (`AC-L5-001`).

---

## 8. Data Persistence (`CRAFTORIA-DATABASE-SCHEMA.md`)

- **Directory Layout:**
  - `data/craftoria.db` (+ `-wal`, `-shm`) — all 49 tables + `memories_fts`.
  - `workspaces/<workspace_id>/` — user project files + `checkpoints/`.
  - `artifacts/` — generated `G5` deliverables.
  - `skills/` — user-managed/self-learned `SKILL.md` files.
  - `backups/` — `M9` backup archives.
- **Permissions:** `0700` directories, `0600` DB/config files on Linux/Docker.

---

## 9. Backup Strategy (`M9`)

```mermaid
flowchart LR
    TRIG["Manual / Scheduled Backup (POST /api/v1/backups)"] --> SNAP["SQLite Online Backup (VACUUM INTO tmp.db)"]
    SNAP --> PACK["Archive DB + Workspaces + Artifacts + Config + Skills (Exclude Plaintext I4 Secrets)"]
    PACK --> HASH["Compute checksum_sha256 + Write backup_records"]
```

- **WAL Consistency:** Always uses SQLite's transaction-safe `VACUUM INTO` (or `sqlite3_backup`), never raw `cp craftoria.db` while running (`AC-M9-001`). Plaintext secrets are excluded (`includes_secrets_encrypted = 0`).

---

## 10. Restore and Disaster Recovery (`M9`)

```mermaid
flowchart LR
    REQ["POST /api/v1/backups/{id}/restore (backups:admin + confirm=true)"] --> VER["1. Verify SHA-256 Checksum & Schema Version"]
    VER -->|Mismatch| ABORT["422 CHECKSUM_MISMATCH (Live Data Untouched)"]
    VER -->|Valid| STAGE["2. Extract to Temp + PRAGMA integrity_check;"]
    STAGE --> SWAP["3. Atomic Replace DB & Workspaces + Restart/Reconcile"]
```

- **Proposed Recovery Targets (`PROPOSED`):** RPO `<= 24h` (daily scheduled backup, or `<= 1h` with frequent cron); RTO `<= 15 min` (Docker volume / archive restore).
- **Scenarios:** Covers VPS loss (redeploy Compose + restore archive + re-enter `I4` secrets), failed update (restore pre-update snapshot), and DB corruption (`AC-M9-002`).

---

## 11. Update System

```mermaid
flowchart LR
    CHK["Check Release Metadata (User-Controlled, Never Forced)"] --> DL["Download Signed Binary / Pull Pinned Docker Image"]
    DL --> VER["Verify Checksum & Signature"]
    VER --> BKP["Mandatory Pre-Update M9 Backup"]
    BKP --> APPLY["Replace Binary / Recreate Container -> Run Migrations"]
```

- Users explicitly trigger updates (`craftoria update` or `docker compose pull && up -d`); never silent destructive auto-updates.

---

## 12. Database Migrations

```mermaid
flowchart LR
    LOCK["Acquire Migration Lock on Startup"] --> BKP["Auto-Snapshot DB Before Applying New Migrations"]
    BKP --> RUN["Execute Ordered Forward SQLx Migrations (Transactional)"]
    RUN -->|Success| CHECK["PRAGMA foreign_key_check + Start Server"]
    RUN -->|Failure| HALT["Abort Startup Cleanly & Instruct Restore from Pre-Migration Snapshot"]
```

- Migrations are forward-only; irreversible data transformations are never auto-reversed—rollback restores the pre-migration `M9` backup.

---

## 13. Rollback Strategy

```mermaid
flowchart LR
    FAIL["Post-Update Issue Detected"] --> CHK{"Schema Version Changed?"}
    CHK -->|No| BIN["Revert Binary / Pin Previous Docker Image Tag"]
    CHK -->|Yes| RESTORE["Restore Pre-Update M9 Backup + Revert Binary/Image"]
```

---

## 14. Security and Hardening (`CRAFTORIA-SECURITY-ARCHITECTURE.md`)

```mermaid
flowchart TB
    LOCAL_SEC["Local: 127.0.0.1 Bind, OS Keychain (I4), 0600 Perms, Forced Auth if 0.0.0.0"]
    CLOUD_SEC["Cloud: TLS Reverse Proxy, Mandatory I8 Auth, Non-Root Container, Internal Bridge, Firewall 80/443 Only"]
```

- Admin APIs and SQLite files are never publicly exposed; `I4` secrets are never baked into Docker images or `compose.yaml`.

---

## 15. Network and Connectivity

- **Modes:** Fully local (offline UI/World/History), Local + Ollama, Local + Cloud Providers, Self-Hosted Cloud (`HTTPS`/`WSS` via reverse proxy).
- **Degradation:** Internet/provider outage pauses only AI reasoning; local workspace, history, artifacts, and World View remain usable.

---

## 16. Monitoring and Logging

- Structured `tracing` logs (`JSON` in Cloud, compact in Local) with `I4` secret redaction, `GET /health` (`K8` liveness), `GET /api/v1/system/status` (DB, providers, disk, WS), and configurable log rotation.

---

## 17. Resource Requirements (`PROPOSED` Estimates)

| Deployment Profile | CPU | RAM (App + DB) | Browser RAM (World View) | Disk (App + DB Base) | Local AI (Ollama) Note |
|---|---|---|---|---|---|
| **Local Minimum (Ref Hardware)** | 2-core (e.g., i3-1115G4) | `~100–250 MiB` | `< 400 MiB` (`< 150 MiB` Dashboard) | `~500 MiB` + workspaces | **Separate:** Local 7B–8B models require `+6–12 GB` RAM/VRAM |
| **Small Self-Hosted VPS** | 2 vCPU | `1–2 GB` | Client-side | `20 GB` SSD | Cloud providers only |
| **Medium Self-Hosted VPS** | 4 vCPU | `4 GB` | Client-side | `50+ GB` SSD | Supports parallel subagents & batches |

---

## 18. Release and Distribution

```mermaid
flowchart LR
    TAG["Git Release Tag (SemVer vX.Y.Z)"] --> BUILD["Reproducible Multi-Platform Build (Win11, Linux, macOS, Docker Multi-Arch)"]
    BUILD --> SBOM["Generate SHA-256 Checksums, SBOM & License Notice"]
    SBOM --> SIGN["Sign Release Artifacts"]
    SIGN --> PUB["Publish Binaries + Docker Image + Release Notes"]
```

---

## 19. Uninstallation and Data Ownership

```mermaid
flowchart LR
    UNINST["Uninstall Craftoria"] --> BIN["Remove Binaries / Containers / Images"]
    BIN --> ASK{"User Explicitly Confirms Purge Data?"}
    ASK -->|No (Default)| KEEP["Preserve craftoria.db, Workspaces, Backups & Config"]
    ASK -->|Yes (Explicit Flag)| PURGE["Optional Export First -> Delete Persistent Data"]
```

- Ordinary uninstallation (`craftoria uninstall` or `docker compose down`) **never** deletes persistent volumes, SQLite databases, workspaces, or backups.

---

## 20. Upgrade and Compatibility Matrix

| App Version | Schema Version | Upgrade Path | Notes |
|---|---|---|---|
| `v0.1.x` → `v0.2.x` | `N` → `N+k` | Automatic forward SQLx migration + pre-update `M9` snapshot | Incompatible downgrade requires `M9` restore |
| Backup Archive | Matches `schema_version <= app_schema_version` | Verified on `POST /api/v1/backups/{id}/restore` | Newer archive on older binary rejected cleanly |

---

## 21. Testing and Deployment Validation (`CRAFTORIA-TESTING-STRATEGY.md`)

Validates: fresh Windows 11 / Linux / Docker Compose installs, first-run without AI provider, `SIGINT`/`SIGTERM` graceful shutdown, container recreate volume persistence (`Section 10.2`), `M9` WAL-safe backup/restore (`AC-M9-001`, `AC-M9-002`), update + rollback, and non-root container permissions.

---

## 22. Risks and Limitations

1. **Docker Single-Container Shell Scope:** Mitigated by non-root UID, `cap_drop: [ALL]`, `I4` env stripping, and `I3` approvals.
2. **Irreversible Schema Migrations:** Mitigated by mandatory pre-migration `M9` backup.

---

## 23. Unresolved Decisions

- `OD-DEP-1`: Primary Windows installer format (portable `.zip` + `.msi` vs. `winget` manifest).
- `OD-DEP-2`: Docker Cloud encrypted secret vault backend (`OD-SEC-3`) & optional passphrase-encrypted secret export (`M9`).
- `OD-DEP-3`: Release signing key infrastructure (Cosign / Minisign / GPG).

---

## 24. Implementation Dependencies

- **Phase 1:** Figment config (`L5`), SQLite WAL + SQLx migrations, `/health` (`K8`), static Svelte embedding/serving.
- **Phase 8 (Release):** Multi-stage `Dockerfile`, `compose.yaml` + Caddy/Nginx template, `M9` `VACUUM INTO` backup/restore, release CI pipeline.

---

## 25. Implementation Readiness Checklist

- [x] All 14 required source documents reviewed.
- [x] Local (Windows 11 / Linux / macOS) and Self-Hosted Cloud (Docker Compose) architectures defined.
- [x] Non-root Docker, persistent volumes, WAL-safe `M9` backups, forward migrations, update, rollback, and data-preserving uninstallation specified.
- [x] All 15+ Mermaid diagrams included.
- [ ] Resolve `OD-DEP-1` through `OD-DEP-3` in Phase 8 Release Engineering.
