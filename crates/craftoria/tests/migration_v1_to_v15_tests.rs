use std::path::PathBuf;

use sqlx::Row;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use tempfile::TempDir;

#[tokio::test]
async fn sequential_forward_migration_v1_through_v15_preserves_fk_and_fts_integrity() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("v1_to_v15.db");
    let src_migs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../migrations");

    let mut all_files: Vec<(u32, String, PathBuf)> = std::fs::read_dir(&src_migs)
        .expect("read migrations dir")
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".sql") {
                return None;
            }
            let ver = name.split('_').next()?.parse::<u32>().ok()?;
            Some((ver, name, e.path()))
        })
        .collect();
    all_files.sort_by_key(|(v, _, _)| *v);
    assert!(
        all_files.len() >= 15,
        "expected at least 15 migration files, found {}",
        all_files.len()
    );

    let opts = SqliteConnectOptions::new()
        .filename(&db_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .expect("connect sqlite");

    let stage_dir = tmp.path().join("staged_migs");
    std::fs::create_dir_all(&stage_dir).expect("create stage dir");

    for (ver, name, path) in &all_files {
        std::fs::copy(path, stage_dir.join(name)).expect("copy migration");
        let migrator = Migrator::new(stage_dir.as_path())
            .await
            .expect("load migrator");
        migrator
            .run(&pool)
            .await
            .unwrap_or_else(|e| panic!("forward migration step v{ver} ({name}) failed: {e}"));

        // Verify zero foreign key violations after every single version step.
        let fk_violations = sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(&pool)
            .await
            .expect("fk check");
        assert!(
            fk_violations.is_empty(),
            "FK violations detected after v{ver}: {}",
            fk_violations.len()
        );

        // Seed a pre-v3 memory row right after v2 (before v3 FTS5 sync triggers exist)
        // so we can prove v15's `memories_fts` rebuild backfills legacy rows (`F-23`).
        if *ver == 2 {
            sqlx::query(
                "INSERT INTO memories (id, scope_type, scope_id, content_redacted, tags_json) VALUES ('mem_pre_v3', 'user', 'default', 'legacy_pre_v3_fts_needle_xyz', '[]')",
            )
            .execute(&pool)
            .await
            .expect("seed pre-v3 memory");
        }
    }

    // 1. Pre-v3 memory row MUST be searchable via `memories_fts` after v15 rebuild (`F-23`).
    let fts_hits: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM memories m JOIN memories_fts f ON f.rowid = m.rowid WHERE memories_fts MATCH 'legacy_pre_v3_fts_needle_xyz'",
    )
    .fetch_one(&pool)
    .await
    .expect("query memories_fts");
    assert_eq!(
        fts_hits, 1,
        "v15 FTS5 rebuild must index pre-v3 memories rows"
    );

    // 2. Verify key v15 indexes exist and duplicate legacy indexes were dropped (`F-23`, `F-31`).
    let idx_names: Vec<String> = sqlx::query("SELECT name FROM sqlite_master WHERE type = 'index'")
        .fetch_all(&pool)
        .await
        .expect("list indexes")
        .into_iter()
        .map(|r| r.get::<String, _>("name"))
        .collect();

    for expected in [
        "idx_artifacts_task",
        "idx_checkpoints_workspace",
        "idx_tasks_agent_status",
        "idx_tasks_created_id",
        "idx_approvals_task_status",
        "idx_hook_executions_trigger_event",
        "idx_error_records_fingerprint_created",
        "idx_notifications_target_category",
        "idx_structured_logs_timestamp_id",
        "idx_system_events_status_created",
    ] {
        assert!(
            idx_names.iter().any(|n| n == expected),
            "expected index '{expected}' missing after v15"
        );
    }
    assert!(
        !idx_names
            .iter()
            .any(|n| n == "idx_checkpoints_workspace_created"),
        "duplicate idx_checkpoints_workspace_created should be dropped"
    );
    // Confirm idx_artifacts_task was upgraded in-place to include created_at.
    let art_idx_sql: String = sqlx::query_scalar(
        "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'idx_artifacts_task'",
    )
    .fetch_one(&pool)
    .await
    .expect("idx_artifacts_task sql");
    assert!(
        art_idx_sql.contains("created_at"),
        "idx_artifacts_task should be composite (task_id, created_at DESC): {art_idx_sql}"
    );

    pool.close().await;
}
