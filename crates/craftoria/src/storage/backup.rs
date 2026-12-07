use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool, sqlite::SqliteConnectOptions};

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::security::redaction::SecretRedactor;
use crate::storage::Database;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupFileEntry {
    pub path: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
    pub backup_id: String,
    #[serde(default)]
    pub label: Option<String>,
    pub craftoria_version: String,
    pub schema_version: i64,
    pub db_sha256: String,
    pub includes_secrets_encrypted: bool,
    #[serde(default)]
    pub components: Vec<String>,
    #[serde(default)]
    pub files: Vec<BackupFileEntry>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupSummary {
    pub id: String,
    pub archive_path: String,
    pub checksum_sha256: String,
    pub manifest: BackupManifest,
    pub status: String,
    pub integrity_ok: bool,
}

#[derive(Clone, Default)]
pub struct BackupScope {
    pub label: Option<String>,
    pub workspaces: Vec<(String, PathBuf)>,
    pub artifacts_dir: Option<PathBuf>,
    pub skills_dir: Option<PathBuf>,
    pub config_snapshot: Option<Value>,
    pub redactor: Option<SecretRedactor>,
}

#[derive(Debug, Clone, Default)]
pub struct RestoreScopeTargets {
    pub workspaces: Vec<(String, PathBuf)>,
    pub artifacts_dir: Option<PathBuf>,
    pub skills_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupRecordRow {
    pub id: String,
    pub label: Option<String>,
    pub archive_path: String,
    pub checksum_sha256: String,
    pub craftoria_version: String,
    pub schema_version: i64,
    pub includes_secrets_encrypted: bool,
    pub components: Vec<String>,
    pub status: String,
    pub created_at: String,
}

/// WAL-safe SQLite + workspace/artifacts/skills/config backup, SHA-256 verification, and atomic restore (`L4`, `M9`).
/// Strictly excludes unencrypted secret vault & master key files (`SECURITY-ARCHITECTURE` §12.3).
pub struct BackupService;

impl BackupService {
    /// Minimal DB-only backup preserved for backwards-compatible L4 callers.
    pub async fn create_backup(
        db: &Database,
        output_path: &Path,
        verify: bool,
    ) -> Result<BackupSummary> {
        Self::create_full_backup(db, output_path, verify, &BackupScope::default()).await
    }

    /// Create a full WAL-safe backup including SQLite snapshot (`VACUUM INTO`) plus configured
    /// workspaces, artifacts, user-managed skills, and redacted runtime config (`M9`).
    pub async fn create_full_backup(
        db: &Database,
        output_path: &Path,
        verify: bool,
        scope: &BackupScope,
    ) -> Result<BackupSummary> {
        if let Some(parent) = output_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| {
                CraftoriaError::Storage(format!("create backup output directory: {e}"))
            })?;
        }

        let backup_id = format!("bak_{}", new_id());
        let staging_dir = std::env::temp_dir().join(format!("craftoria_bak_{backup_id}"));
        std::fs::create_dir_all(&staging_dir)
            .map_err(|e| CraftoriaError::Storage(format!("create backup staging dir: {e}")))?;

        let db_stage_path = staging_dir.join("craftoria.db");
        if let Err(e) = db.vacuum_into(&db_stage_path).await {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(e);
        }

        let db_bytes = match std::fs::read(&db_stage_path) {
            Ok(b) => b,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return Err(CraftoriaError::Storage(format!(
                    "read staged backup DB: {e}"
                )));
            }
        };
        let db_sha256 = sha256_hex(&db_bytes);

        let schema_version: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(version), 1) FROM _sqlx_migrations WHERE success = 1",
        )
        .fetch_one(db.read_pool())
        .await
        .unwrap_or(1);

        let mut archived_files: Vec<(String, Vec<u8>)> = Vec::new();
        let mut manifest_files: Vec<BackupFileEntry> = Vec::new();
        let mut components = vec!["database".to_string()];

        archived_files.push(("craftoria.db".to_string(), db_bytes));

        if !scope.workspaces.is_empty() {
            let mut any_ws = false;
            for (ws_id, ws_root) in &scope.workspaces {
                if ws_root.is_dir() {
                    collect_safe_dir_files(
                        ws_root,
                        ws_root,
                        &format!("workspaces/{ws_id}"),
                        &mut archived_files,
                        &mut manifest_files,
                    )?;
                    any_ws = true;
                }
            }
            if any_ws {
                components.push("workspaces".to_string());
            }
        }

        if let Some(ref artifacts_dir) = scope.artifacts_dir
            && artifacts_dir.is_dir()
        {
            collect_safe_dir_files(
                artifacts_dir,
                artifacts_dir,
                "artifacts",
                &mut archived_files,
                &mut manifest_files,
            )?;
            components.push("artifacts".to_string());
        }

        if let Some(ref skills_dir) = scope.skills_dir
            && skills_dir.is_dir()
        {
            collect_safe_dir_files(
                skills_dir,
                skills_dir,
                "skills",
                &mut archived_files,
                &mut manifest_files,
            )?;
            components.push("skills".to_string());
        }

        if let Some(ref cfg) = scope.config_snapshot {
            let fallback_redactor = SecretRedactor::new();
            let redactor = scope.redactor.as_ref().unwrap_or(&fallback_redactor);
            let scrubbed = redactor.redact_json(cfg);
            let cfg_bytes = serde_json::to_vec_pretty(&scrubbed).map_err(|e| {
                CraftoriaError::Internal(format!("serialize backup config snapshot: {e}"))
            })?;
            manifest_files.push(BackupFileEntry {
                path: "config/system_config.json".to_string(),
                sha256: sha256_hex(&cfg_bytes),
                size_bytes: cfg_bytes.len() as u64,
            });
            archived_files.push(("config/system_config.json".to_string(), cfg_bytes));
            components.push("config".to_string());
        }

        let now = now_utc_iso();
        let manifest = BackupManifest {
            backup_id: backup_id.clone(),
            label: scope.label.clone(),
            craftoria_version: env!("CARGO_PKG_VERSION").to_string(),
            schema_version,
            db_sha256,
            includes_secrets_encrypted: false,
            components: components.clone(),
            files: manifest_files,
            created_at: now.clone(),
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| CraftoriaError::Internal(format!("serialize backup manifest: {e}")))?;

        let mut tar_entries: Vec<(&str, &[u8])> = Vec::with_capacity(archived_files.len() + 1);
        tar_entries.push(("manifest.json", &manifest_bytes));
        for (path, data) in &archived_files {
            tar_entries.push((path.as_str(), data.as_slice()));
        }

        let tmp_tar_path = staging_dir.join("archive.tar");
        if let Err(e) = write_ustar_archive(&tmp_tar_path, &tar_entries) {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(e);
        }

        let tar_bytes = std::fs::read(&tmp_tar_path).map_err(|e| {
            let _ = std::fs::remove_dir_all(&staging_dir);
            CraftoriaError::Storage(format!("read backup archive: {e}"))
        })?;
        let archive_checksum = sha256_hex(&tar_bytes);

        let atomic_out = PathBuf::from(format!("{}.{}.tmp", output_path.display(), new_id()));
        if let Err(e) = std::fs::write(&atomic_out, &tar_bytes) {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(CraftoriaError::Storage(format!(
                "write temp backup archive '{}': {e}",
                atomic_out.display()
            )));
        }
        set_mode_0600(&atomic_out);
        if let Err(e) = std::fs::rename(&atomic_out, output_path) {
            let _ = std::fs::remove_file(&atomic_out);
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(CraftoriaError::Storage(format!(
                "commit backup archive '{}': {e}",
                output_path.display()
            )));
        }
        set_mode_0600(output_path);
        let _ = std::fs::remove_dir_all(&staging_dir);

        let mut integrity_ok = true;
        let status = if verify {
            let verified = Self::verify_backup(output_path).await?;
            integrity_ok = verified.integrity_ok;
            "verified".to_string()
        } else {
            "created".to_string()
        };

        let components_str = serde_json::to_string(&components).unwrap_or_else(|_| "[]".into());
        let mut tx = db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO backup_records (
                id, label, archive_path, checksum_sha256, craftoria_version, schema_version,
                includes_secrets_encrypted, components_json, status, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, 0, ?, ?, ?)
            "#,
        )
        .bind(&backup_id)
        .bind(&scope.label)
        .bind(output_path.to_string_lossy().into_owned())
        .bind(&archive_checksum)
        .bind(&manifest.craftoria_version)
        .bind(manifest.schema_version)
        .bind(&components_str)
        .bind(&status)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        Ok(BackupSummary {
            id: backup_id,
            archive_path: output_path.to_string_lossy().into_owned(),
            checksum_sha256: archive_checksum,
            manifest,
            status,
            integrity_ok,
        })
    }

    pub async fn verify_backup(archive_path: &Path) -> Result<BackupSummary> {
        Self::verify_backup_checked(archive_path, None, None).await
    }

    /// Verify archive integrity, per-file SHA-256 checksums, optional archive SHA-256 match,
    /// schema compatibility ceiling, SQLite `PRAGMA integrity_check`, and absence of secret files.
    pub async fn verify_backup_checked(
        archive_path: &Path,
        max_supported_schema: Option<i64>,
        expected_archive_sha256: Option<&str>,
    ) -> Result<BackupSummary> {
        let tar_bytes = std::fs::read(archive_path).map_err(|e| {
            CraftoriaError::Storage(format!(
                "read backup archive '{}': {e}",
                archive_path.display()
            ))
        })?;
        let archive_checksum = sha256_hex(&tar_bytes);

        if let Some(expected_sha) = expected_archive_sha256
            && archive_checksum != expected_sha
        {
            return Err(CraftoriaError::validation(
                "CHECKSUM_MISMATCH",
                format!(
                    "backup archive checksum mismatch (expected {expected_sha}, got {archive_checksum})"
                ),
            ));
        }

        let entries = read_ustar_archive(&tar_bytes)?;
        for (name, _) in &entries {
            validate_safe_archive_entry_name(name)?;
        }

        let manifest_bytes = entries
            .iter()
            .find(|(n, _)| n == "manifest.json")
            .map(|(_, b)| b.as_slice())
            .ok_or_else(|| {
                CraftoriaError::validation(
                    "BACKUP_MISSING_MANIFEST",
                    "archive missing manifest.json",
                )
            })?;
        let manifest: BackupManifest = serde_json::from_slice(manifest_bytes).map_err(|e| {
            CraftoriaError::validation("BACKUP_INVALID_MANIFEST", format!("corrupt manifest: {e}"))
        })?;

        if manifest.schema_version < 1 {
            return Err(CraftoriaError::validation(
                "INCOMPATIBLE_BACKUP_SCHEMA",
                format!("invalid backup schema version {}", manifest.schema_version),
            ));
        }
        if let Some(max_ver) = max_supported_schema
            && manifest.schema_version > max_ver
        {
            return Err(CraftoriaError::validation(
                "INCOMPATIBLE_BACKUP_SCHEMA",
                format!(
                    "backup schema_version {} exceeds current supported schema_version {max_ver}",
                    manifest.schema_version
                ),
            ));
        }

        let db_bytes = entries
            .iter()
            .find(|(n, _)| n == "craftoria.db")
            .map(|(_, b)| b.as_slice())
            .ok_or_else(|| {
                CraftoriaError::validation("BACKUP_MISSING_DB", "archive missing craftoria.db")
            })?;

        let actual_db_sha = sha256_hex(db_bytes);
        if actual_db_sha != manifest.db_sha256 {
            return Err(CraftoriaError::validation(
                "CHECKSUM_MISMATCH",
                format!(
                    "craftoria.db sha256 mismatch (expected {}, got {})",
                    manifest.db_sha256, actual_db_sha
                ),
            ));
        }

        // Verify per-file checksums declared in manifest.
        for mf in &manifest.files {
            let Some((_, data)) = entries.iter().find(|(n, _)| n == &mf.path) else {
                return Err(CraftoriaError::validation(
                    "BACKUP_MISSING_FILE",
                    format!("archive missing declared file '{}'", mf.path),
                ));
            };
            let actual_sha = sha256_hex(data);
            if actual_sha != mf.sha256 {
                return Err(CraftoriaError::validation(
                    "CHECKSUM_MISMATCH",
                    format!(
                        "checksum mismatch for '{}' (expected {}, got {})",
                        mf.path, mf.sha256, actual_sha
                    ),
                ));
            }
        }

        // Write extracted DB to temp path and run `PRAGMA integrity_check` + core table probe.
        struct TempDirGuard(PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let temp_dir = std::env::temp_dir().join(format!("craftoria_verify_{}", new_id()));
        std::fs::create_dir_all(&temp_dir)
            .map_err(|e| CraftoriaError::Storage(format!("create verify temp dir: {e}")))?;
        let _temp_guard = TempDirGuard(temp_dir.clone());
        let temp_db = temp_dir.join("verify.db");
        std::fs::write(&temp_db, db_bytes)
            .map_err(|e| CraftoriaError::Storage(format!("write temp verify DB: {e}")))?;
        set_mode_0600(&temp_db);

        let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", temp_db.display()))
            .map_err(|e| CraftoriaError::Storage(format!("sqlite verify options: {e}")))?
            .read_only(true);
        let pool = SqlitePool::connect_with(opts).await?;
        let check: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(&pool)
            .await?;
        let core_tables: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('agents', 'tasks', 'sessions', 'workspaces')",
        )
        .fetch_one(&pool)
        .await
        .unwrap_or(0);
        pool.close().await;

        if !check.eq_ignore_ascii_case("ok") {
            return Err(CraftoriaError::validation(
                "BACKUP_SQLITE_CORRUPT",
                format!("PRAGMA integrity_check failed: {check}"),
            ));
        }
        if core_tables < 4 {
            return Err(CraftoriaError::validation(
                "INCOMPATIBLE_BACKUP_SCHEMA",
                "backup SQLite snapshot missing core Craftoria tables",
            ));
        }

        Ok(BackupSummary {
            id: manifest.backup_id.clone(),
            archive_path: archive_path.to_string_lossy().into_owned(),
            checksum_sha256: archive_checksum,
            manifest,
            status: "verified".to_string(),
            integrity_ok: true,
        })
    }

    pub async fn restore_backup(
        archive_path: &Path,
        target_db_path: &Path,
    ) -> Result<BackupSummary> {
        Self::restore_full_backup(
            archive_path,
            target_db_path,
            &RestoreScopeTargets::default(),
            None,
            None,
        )
        .await
    }

    /// Verify archive integrity & schema compatibility BEFORE touching live data, then
    /// atomically restore `craftoria.db` and bundled workspace/artifact/skill files (`M9`).
    pub async fn restore_full_backup(
        archive_path: &Path,
        target_db_path: &Path,
        targets: &RestoreScopeTargets,
        max_supported_schema: Option<i64>,
        expected_archive_sha256: Option<&str>,
    ) -> Result<BackupSummary> {
        let verified = Self::verify_backup_checked(
            archive_path,
            max_supported_schema,
            expected_archive_sha256,
        )
        .await?;
        let tar_bytes = std::fs::read(archive_path)
            .map_err(|e| CraftoriaError::Storage(format!("read archive: {e}")))?;
        let entries = read_ustar_archive(&tar_bytes)?;

        let db_bytes = entries
            .iter()
            .find(|(n, _)| n == "craftoria.db")
            .map(|(_, b)| b.as_slice())
            .ok_or_else(|| {
                CraftoriaError::validation("BACKUP_MISSING_DB", "archive missing craftoria.db")
            })?;

        if let Some(parent) = target_db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| CraftoriaError::Storage(format!("create target DB dir: {e}")))?;
        }

        if target_db_path.exists() {
            let bak =
                Path::new(&format!("{}.pre-restore.bak", target_db_path.display())).to_path_buf();
            std::fs::copy(target_db_path, &bak).map_err(|e| {
                CraftoriaError::Storage(format!("preserve pre-restore backup: {e}"))
            })?;
            set_mode_0600(&bak);
        }

        for ext in ["-wal", "-shm"] {
            let sidecar = Path::new(&format!("{}{ext}", target_db_path.display())).to_path_buf();
            if sidecar.exists() {
                let _ = std::fs::remove_file(sidecar);
            }
        }

        let tmp_restore =
            Path::new(&format!("{}.restoring.tmp", target_db_path.display())).to_path_buf();
        std::fs::write(&tmp_restore, db_bytes)
            .map_err(|e| CraftoriaError::Storage(format!("write temp restore DB: {e}")))?;
        set_mode_0600(&tmp_restore);
        std::fs::rename(&tmp_restore, target_db_path)
            .map_err(|e| CraftoriaError::Storage(format!("swap restored DB file: {e}")))?;
        set_mode_0600(target_db_path);

        // Merge any workspaces recorded inside the restored DB so CLI & deleted-workspace restores work (`F-05`).
        let mut merged_workspaces = targets.workspaces.clone();
        if let Ok(db_ws) = Self::load_workspaces_from_db_file(target_db_path).await {
            for (ws_id, ws_root) in db_ws {
                if !merged_workspaces.iter().any(|(id, _)| id == &ws_id) {
                    merged_workspaces.push((ws_id, ws_root));
                }
            }
        }

        // Restore non-DB scoped directories (never writing outside allowed roots or following symlinks).
        for (entry_path, data) in &entries {
            if let Some(rest) = entry_path.strip_prefix("workspaces/") {
                if let Some((ws_id, rel)) = rest.split_once('/')
                    && let Some((_, dest_root)) =
                        merged_workspaces.iter().find(|(id, _)| id == ws_id)
                {
                    write_restored_file_safe(dest_root, rel, data)?;
                }
            } else if let Some(rel) = entry_path.strip_prefix("artifacts/")
                && let Some(ref dest_root) = targets.artifacts_dir
            {
                write_restored_file_safe(dest_root, rel, data)?;
            } else if let Some(rel) = entry_path.strip_prefix("skills/")
                && let Some(ref dest_root) = targets.skills_dir
            {
                write_restored_file_safe(dest_root, rel, data)?;
            }
        }

        let mut summary = verified;
        summary.status = "restored".to_string();
        Ok(summary)
    }

    /// Online restore against a live `Database` instance without unlinking the open SQLite inode (`F-05`).
    pub async fn restore_live_backup(
        db: &Database,
        archive_path: &Path,
        target_db_path: &Path,
        targets: &RestoreScopeTargets,
        max_supported_schema: Option<i64>,
        expected_archive_sha256: Option<&str>,
    ) -> Result<BackupSummary> {
        let verified = Self::verify_backup_checked(
            archive_path,
            max_supported_schema,
            expected_archive_sha256,
        )
        .await?;
        let archive_owned = archive_path.to_path_buf();
        let entries = tokio::task::spawn_blocking(move || -> Result<Vec<(String, Vec<u8>)>> {
            let tar_bytes = std::fs::read(&archive_owned)
                .map_err(|e| CraftoriaError::Storage(format!("read archive: {e}")))?;
            read_ustar_archive(&tar_bytes)
        })
        .await
        .map_err(|e| CraftoriaError::Internal(format!("backup read join error: {e}")))??;

        let db_bytes = entries
            .iter()
            .find(|(n, _)| n == "craftoria.db")
            .map(|(_, b)| b.as_slice())
            .ok_or_else(|| {
                CraftoriaError::validation("BACKUP_MISSING_DB", "archive missing craftoria.db")
            })?;

        struct TempDirGuard(PathBuf);
        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let stage_dir = std::env::temp_dir().join(format!("craftoria_live_restore_{}", new_id()));
        std::fs::create_dir_all(&stage_dir)
            .map_err(|e| CraftoriaError::Storage(format!("create restore stage dir: {e}")))?;
        let _stage_guard = TempDirGuard(stage_dir.clone());
        let staged_db = stage_dir.join("restore_src.db");
        std::fs::write(&staged_db, db_bytes)
            .map_err(|e| CraftoriaError::Storage(format!("write staged restore DB: {e}")))?;
        set_mode_0600(&staged_db);

        // Atomically replace live SQLite contents in place (zero split-brain / zero unlinked inode).
        db.restore_live_from_file(&staged_db, target_db_path)
            .await?;

        // Collect workspace roots from restored DB as well as caller-supplied targets.
        let mut merged_workspaces = targets.workspaces.clone();
        if let Ok(rows) =
            sqlx::query_as::<_, (String, String)>("SELECT id, root_path FROM workspaces")
                .fetch_all(db.read_pool())
                .await
        {
            for (ws_id, root) in rows {
                if !merged_workspaces.iter().any(|(id, _)| id == &ws_id) {
                    merged_workspaces.push((ws_id, PathBuf::from(root)));
                }
            }
        }

        let artifacts_dir = targets.artifacts_dir.clone();
        let skills_dir = targets.skills_dir.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            for (entry_path, data) in &entries {
                if let Some(rest) = entry_path.strip_prefix("workspaces/") {
                    if let Some((ws_id, rel)) = rest.split_once('/')
                        && let Some((_, dest_root)) =
                            merged_workspaces.iter().find(|(id, _)| id == ws_id)
                    {
                        write_restored_file_safe(dest_root, rel, data)?;
                    }
                } else if let Some(rel) = entry_path.strip_prefix("artifacts/")
                    && let Some(ref dest_root) = artifacts_dir
                {
                    write_restored_file_safe(dest_root, rel, data)?;
                } else if let Some(rel) = entry_path.strip_prefix("skills/")
                    && let Some(ref dest_root) = skills_dir
                {
                    write_restored_file_safe(dest_root, rel, data)?;
                }
            }
            Ok(())
        })
        .await
        .map_err(|e| CraftoriaError::Internal(format!("restore files join error: {e}")))??;

        let mut summary = verified;
        summary.status = "restored".to_string();
        Ok(summary)
    }

    pub async fn load_workspaces_from_db_file(db_path: &Path) -> Result<Vec<(String, PathBuf)>> {
        let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", db_path.display()))
            .map_err(|e| CraftoriaError::Storage(format!("sqlite options: {e}")))?
            .read_only(true);
        let pool = SqlitePool::connect_with(opts).await?;
        let rows: Vec<(String, String)> = sqlx::query_as("SELECT id, root_path FROM workspaces")
            .fetch_all(&pool)
            .await
            .unwrap_or_default();
        pool.close().await;
        Ok(rows
            .into_iter()
            .map(|(id, p)| (id, PathBuf::from(p)))
            .collect())
    }

    pub async fn list_records(db: &Database) -> Result<Vec<BackupRecordRow>> {
        let rows = sqlx::query(
            r#"
            SELECT id, label, archive_path, checksum_sha256, craftoria_version,
                   schema_version, includes_secrets_encrypted, components_json, status, created_at
            FROM backup_records
            ORDER BY created_at DESC
            LIMIT 200
            "#,
        )
        .fetch_all(db.read_pool())
        .await?;
        Ok(rows.into_iter().map(row_to_backup_record).collect())
    }

    pub async fn get_record(db: &Database, id: &str) -> Result<BackupRecordRow> {
        let row = sqlx::query(
            r#"
            SELECT id, label, archive_path, checksum_sha256, craftoria_version,
                   schema_version, includes_secrets_encrypted, components_json, status, created_at
            FROM backup_records
            WHERE id = ?
            "#,
        )
        .bind(id)
        .fetch_optional(db.read_pool())
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found("BACKUP_NOT_FOUND", format!("backup '{id}' not found"))
        })?;
        Ok(row_to_backup_record(row))
    }

    pub async fn mark_status(db: &Database, id: &str, status: &str) -> Result<()> {
        let mut tx = db.begin_write().await?;
        sqlx::query("UPDATE backup_records SET status = ? WHERE id = ?")
            .bind(status)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

fn row_to_backup_record(r: sqlx::sqlite::SqliteRow) -> BackupRecordRow {
    let comp_raw: String = r.get("components_json");
    let components: Vec<String> = serde_json::from_str(&comp_raw).unwrap_or_default();
    BackupRecordRow {
        id: r.get("id"),
        label: r.get("label"),
        archive_path: r.get("archive_path"),
        checksum_sha256: r.get("checksum_sha256"),
        craftoria_version: r.get("craftoria_version"),
        schema_version: r.get("schema_version"),
        includes_secrets_encrypted: r.get::<i64, _>("includes_secrets_encrypted") != 0,
        components,
        status: r.get("status"),
        created_at: r.get("created_at"),
    }
}

fn is_forbidden_secret_relpath(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    let fname = Path::new(&lower)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    lower.contains("secrets.vault")
        || lower.contains("secrets.master.key")
        || lower.contains("master.key")
        || lower.ends_with(".vault")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.contains("/.ssh/")
        || lower.starts_with(".ssh/")
        || fname == ".env"
        || fname.starts_with(".env.")
        || fname == "id_rsa"
        || fname == "id_ed25519"
}

fn validate_safe_archive_entry_name(name: &str) -> Result<()> {
    if name.starts_with('/')
        || name.starts_with('\\')
        || name.contains("..")
        || is_forbidden_secret_relpath(name)
    {
        return Err(CraftoriaError::forbidden(
            "BACKUP_UNSAFE_ENTRY",
            format!("unsafe entry '{name}' detected inside backup archive"),
        ));
    }
    Ok(())
}

fn collect_safe_dir_files(
    root: &Path,
    dir: &Path,
    archive_prefix: &str,
    out_data: &mut Vec<(String, Vec<u8>)>,
    out_entries: &mut Vec<BackupFileEntry>,
) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|e| {
        CraftoriaError::Storage(format!("read backup source dir '{}': {e}", dir.display()))
    })?;
    for entry in entries {
        let entry = entry.map_err(|e| CraftoriaError::Storage(format!("dir entry: {e}")))?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| CraftoriaError::Storage(format!("stat '{}': {e}", path.display())))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".git" || name_str == "target" || name_str == "node_modules" {
            continue;
        }
        if meta.is_dir() {
            collect_safe_dir_files(root, &path, archive_prefix, out_data, out_entries)?;
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .map_err(|e| CraftoriaError::Storage(format!("strip prefix: {e}")))?;
        let rel_slash = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if rel_slash.is_empty() || is_forbidden_secret_relpath(&rel_slash) {
            continue;
        }
        let archive_path = format!("{archive_prefix}/{rel_slash}");
        if archive_path.len() > 250 {
            continue;
        }
        let data = std::fs::read(&path)
            .map_err(|e| CraftoriaError::Storage(format!("read '{}': {e}", path.display())))?;
        out_entries.push(BackupFileEntry {
            path: archive_path.clone(),
            sha256: sha256_hex(&data),
            size_bytes: data.len() as u64,
        });
        out_data.push((archive_path, data));
    }
    Ok(())
}

fn write_restored_file_safe(dest_root: &Path, rel: &str, data: &[u8]) -> Result<()> {
    validate_safe_archive_entry_name(rel)?;
    let mut clean_rel = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(p) => clean_rel.push(p),
            _ => {
                return Err(CraftoriaError::forbidden(
                    "BACKUP_UNSAFE_ENTRY",
                    format!("invalid path component in restored entry '{rel}'"),
                ));
            }
        }
    }
    if clean_rel.as_os_str().is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(dest_root)
        .map_err(|e| CraftoriaError::Storage(format!("create restore root: {e}")))?;
    let canon_root = std::fs::canonicalize(dest_root)
        .map_err(|e| CraftoriaError::Storage(format!("canonicalize restore root: {e}")))?;

    // Reject symlinks along every path component before creating dirs or writing (`F-15`).
    let mut cur = canon_root.clone();
    let comps: Vec<_> = clean_rel.components().collect();
    for (idx, comp) in comps.iter().enumerate() {
        cur.push(comp);
        if let Ok(meta) = std::fs::symlink_metadata(&cur)
            && meta.file_type().is_symlink()
        {
            return Err(CraftoriaError::forbidden(
                "BACKUP_SYMLINK_ESCAPE",
                format!("refusing to restore through symlink '{}'", cur.display()),
            ));
        }
        if idx + 1 < comps.len() {
            std::fs::create_dir_all(&cur)
                .map_err(|e| CraftoriaError::Storage(format!("create restore dir: {e}")))?;
        }
    }
    std::fs::write(&cur, data).map_err(|e| {
        CraftoriaError::Storage(format!("write restored file '{}': {e}", cur.display()))
    })?;
    Ok(())
}

fn set_mode_0600(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

fn split_ustar_path(path: &str) -> Result<(&str, &str)> {
    if path.len() <= 100 {
        return Ok(("", path));
    }
    if let Some(split_pos) = path[..path.len().min(156)].rfind('/') {
        let prefix = &path[..split_pos];
        let name = &path[split_pos + 1..];
        if prefix.len() <= 155 && name.len() <= 100 && !name.is_empty() {
            return Ok((prefix, name));
        }
    }
    Err(CraftoriaError::validation(
        "TAR_NAME_TOO_LONG",
        format!("entry name '{path}' exceeds ustar prefix+name limits"),
    ))
}

fn write_ustar_archive(path: &Path, entries: &[(&str, &[u8])]) -> Result<()> {
    let mut file = File::create(path)
        .map_err(|e| CraftoriaError::Storage(format!("create tar archive: {e}")))?;

    for (full_name, data) in entries {
        let (prefix, name) = split_ustar_path(full_name)?;
        let mut hdr = [0u8; 512];
        let name_bytes = name.as_bytes();
        hdr[..name_bytes.len()].copy_from_slice(name_bytes);
        write_octal(&mut hdr[100..108], 0o644);
        write_octal(&mut hdr[108..116], 0);
        write_octal(&mut hdr[116..124], 0);
        write_octal(&mut hdr[124..136], data.len() as u64);
        write_octal(&mut hdr[136..148], 0);
        hdr[148..156].fill(b' ');
        hdr[156] = b'0';
        hdr[257..263].copy_from_slice(b"ustar\0");
        hdr[263..265].copy_from_slice(b"00");
        if !prefix.is_empty() {
            let p_bytes = prefix.as_bytes();
            hdr[345..345 + p_bytes.len()].copy_from_slice(p_bytes);
        }

        let checksum: u32 = hdr.iter().map(|&b| b as u32).sum();
        let cksum_str = format!("{checksum:06o}\0 ");
        hdr[148..156].copy_from_slice(cksum_str.as_bytes());

        file.write_all(&hdr)
            .and_then(|_| file.write_all(data))
            .map_err(|e| CraftoriaError::Storage(format!("write tar entry: {e}")))?;

        let rem = data.len() % 512;
        if rem != 0 {
            let pad = vec![0u8; 512 - rem];
            file.write_all(&pad)
                .map_err(|e| CraftoriaError::Storage(format!("write tar pad: {e}")))?;
        }
    }

    let eof = [0u8; 1024];
    file.write_all(&eof)
        .map_err(|e| CraftoriaError::Storage(format!("write tar eof: {e}")))?;
    Ok(())
}

fn read_ustar_archive(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut cursor = std::io::Cursor::new(bytes);
    let mut entries = Vec::new();
    let mut hdr = [0u8; 512];

    while cursor.position() + 512 <= bytes.len() as u64 {
        cursor
            .read_exact(&mut hdr)
            .map_err(|e| CraftoriaError::Storage(format!("read tar header: {e}")))?;
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        let name_end = hdr[..100].iter().position(|&b| b == 0).unwrap_or(100);
        let name = String::from_utf8_lossy(&hdr[..name_end]).into_owned();
        let prefix_end = hdr[345..500].iter().position(|&b| b == 0).unwrap_or(155);
        let prefix = String::from_utf8_lossy(&hdr[345..345 + prefix_end]).into_owned();
        let full_name = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };

        let size_str = String::from_utf8_lossy(&hdr[124..136])
            .trim_matches(|c: char| c == '\0' || c == ' ')
            .to_string();
        let size = usize::from_str_radix(&size_str, 8).map_err(|e| {
            CraftoriaError::validation("BACKUP_CORRUPT_TAR", format!("invalid tar size: {e}"))
        })?;
        // Guard against crafted tar headers claiming multi-GB allocations (`F-15`).
        const MAX_TAR_ENTRY_BYTES: usize = 256 * 1024 * 1024;
        let remaining = (bytes.len() as u64).saturating_sub(cursor.position());
        if size > MAX_TAR_ENTRY_BYTES || (size as u64) > remaining {
            return Err(CraftoriaError::validation(
                "BACKUP_CORRUPT_TAR",
                format!("tar entry '{full_name}' size {size} exceeds archive bounds ({remaining})"),
            ));
        }

        let mut data = vec![0u8; size];
        cursor.read_exact(&mut data).map_err(|e| {
            CraftoriaError::validation("BACKUP_CORRUPT_TAR", format!("truncated tar data: {e}"))
        })?;

        let rem = size % 512;
        if rem != 0 {
            let mut pad = vec![0u8; 512 - rem];
            let _ = cursor.read_exact(&mut pad);
        }
        entries.push((full_name, data));
    }

    Ok(entries)
}

fn write_octal(slot: &mut [u8], value: u64) {
    let width = slot.len() - 1;
    let formatted = format!("{value:0width$o}\0");
    let src = formatted.as_bytes();
    let copy_len = src.len().min(slot.len());
    slot[..copy_len].copy_from_slice(&src[..copy_len]);
}
