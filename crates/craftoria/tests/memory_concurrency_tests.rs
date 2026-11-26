use std::path::PathBuf;

use craftoria::core::new_uuid;
use craftoria::memory::{
    CreateMemoryInput, MemoryRuntimePort, MemoryScope, MemorySearchQuery, MemoryService,
    UpdateMemoryInput,
};
use craftoria::security::CallerContext;
use craftoria::storage::{SqliteStorage, SqliteStorageConfig};

struct TempDb {
    dir: PathBuf,
    db_path: PathBuf,
}

impl TempDb {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("craftoria_{name}_{}", new_uuid()));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        let db_path = dir.join("craftoria.db");
        Self { dir, db_path }
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn concurrent_readers_and_serialized_writers_never_hit_sqlite_busy() {
    let tmp = TempDb::new("concurrency");
    let storage = SqliteStorage::connect(SqliteStorageConfig::for_file(&tmp.db_path))
        .await
        .expect("connect wal db");
    let svc = MemoryService::with_defaults(storage.clone());

    let mut handles = Vec::new();
    for worker in 0..16usize {
        let svc_c = svc.clone();
        handles.push(tokio::spawn(async move {
            let owner = CallerContext::owner("default", ["memories:read", "memories:write"]);
            let scope = MemoryScope::project(format!("ws_{}", worker % 4));

            // Concurrent create -> update -> FTS5 search
            let created = svc_c
                .store_memory(
                    &owner,
                    CreateMemoryInput::new(
                        scope.clone(),
                        format!("Concurrent worker {worker} guideline on WAL serialization."),
                    ),
                )
                .await
                .expect("concurrent store succeeds");

            svc_c
                .update_memory(
                    &owner,
                    &created.memory.id,
                    UpdateMemoryInput {
                        content: Some(format!(
                            "Updated worker {worker} guideline on WAL serialization."
                        )),
                        ..Default::default()
                    },
                )
                .await
                .expect("concurrent update succeeds");

            let mut q = MemorySearchQuery::for_scope(scope);
            q.q = Some("serialization".into());
            let page = svc_c
                .search_scoped(&owner, q)
                .await
                .expect("concurrent read succeeds");
            assert!(!page.items.is_empty());
        }));
    }

    for h in handles {
        h.await.expect("worker task joined cleanly");
    }

    // Verify total persisted rows == 16 and FTS5 count matches exact base table count.
    let base_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memories")
        .fetch_one(storage.read_pool())
        .await
        .expect("count memories");
    let fts_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM memories_fts WHERE memories_fts MATCH '\"serialization\"'",
    )
    .fetch_one(storage.read_pool())
    .await
    .expect("count fts");

    assert_eq!(base_count, 16);
    assert_eq!(fts_count, 16);

    // Verify failed transaction rolls back cleanly leaving zero partial rows in memories or memories_fts.
    let rollback_res: Result<(), craftoria::core::CraftoriaError> = storage
        .write_tx(|tx| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO memories (id, scope_type, scope_id, content_redacted) VALUES ('tmp_rb', 'user', 'default', 'rollback_sentinel_token')",
                )
                .execute(&mut **tx)
                .await?;
                Err(craftoria::core::CraftoriaError::Internal(
                    "simulated transaction abort".to_owned(),
                ))
            })
        })
        .await;
    assert!(rollback_res.is_err());

    let fts_sentinel: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM memories_fts WHERE memories_fts MATCH '\"rollback_sentinel_token\"'",
    )
    .fetch_one(storage.read_pool())
    .await
    .expect("check rollback fts");
    assert_eq!(fts_sentinel, 0);

    storage.shutdown().await.expect("shutdown db");
}
