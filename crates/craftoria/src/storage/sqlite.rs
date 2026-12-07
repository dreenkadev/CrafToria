use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Executor, Sqlite, SqliteConnection, SqlitePool, Transaction};
use tokio::sync::{Mutex, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tracing::{debug, info};

use crate::core::config::DatabaseConfig;
use crate::core::error::{CraftoriaError, Result};

static MIGRATOR: Migrator = sqlx::migrate!("../../migrations");

/// SQLite WAL database coordinator with concurrent reader pool and serialized write transactions.
/// Eliminates `SQLITE_BUSY` under parallel Tokio tasks (`TECHNICAL-ARCHITECTURE` Section 10.1).
#[derive(Clone)]
pub struct Database {
    read_pool: SqlitePool,
    write_pool: SqlitePool,
    write_mutex: Arc<Mutex<()>>,
    write_semaphore: Arc<Semaphore>,
    write_queue_depth: Arc<AtomicUsize>,
}

/// Exclusive serialized write transaction wrapper.
/// Automatically rolls back on drop if not explicitly committed.
pub struct WriteTx {
    tx: Transaction<'static, Sqlite>,
    _guard: OwnedMutexGuard<()>,
    _permit: OwnedSemaphorePermit,
}

impl Deref for WriteTx {
    type Target = SqliteConnection;

    fn deref(&self) -> &Self::Target {
        &self.tx
    }
}

impl DerefMut for WriteTx {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.tx
    }
}

impl WriteTx {
    pub async fn commit(self) -> Result<()> {
        self.tx.commit().await?;
        Ok(())
    }

    pub async fn rollback(self) -> Result<()> {
        self.tx.rollback().await?;
        Ok(())
    }
}

impl Database {
    pub async fn connect(config: &DatabaseConfig) -> Result<Self> {
        ensure_db_dir(&config.path)?;

        let write_opts =
            base_connect_options(&config.path, config.busy_timeout_ms).create_if_missing(true);

        let write_pool = SqlitePoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_millis(config.busy_timeout_ms.max(5000)))
            .connect_with(write_opts)
            .await?;

        // Run PRAGMA quick_check & forward SQLx migrations on the authoritative write pool.
        let quick_check: (String,) = sqlx::query_as("PRAGMA quick_check;")
            .fetch_one(&write_pool)
            .await?;
        if quick_check.0 != "ok" {
            return Err(CraftoriaError::Internal(format!(
                "SQLite quick_check failed: {}",
                quick_check.0
            )));
        }

        MIGRATOR
            .run(&write_pool)
            .await
            .map_err(|e| CraftoriaError::Internal(format!("migration failed: {e}")))?;

        restrict_db_permissions(&config.path);

        let read_opts =
            base_connect_options(&config.path, config.busy_timeout_ms).create_if_missing(false);

        let read_pool = SqlitePoolOptions::new()
            .max_connections(config.read_pool_max_connections)
            .acquire_timeout(Duration::from_millis(config.busy_timeout_ms.max(5000)))
            .after_connect(|conn, _meta| {
                Box::pin(async move {
                    sqlx::query("PRAGMA query_only = ON;")
                        .execute(&mut *conn)
                        .await?;
                    sqlx::query("PRAGMA foreign_keys = ON;")
                        .execute(&mut *conn)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(read_opts)
            .await?;

        info!(
            db_path = %config.path.display(),
            read_conns = config.read_pool_max_connections,
            "SQLite WAL database initialized"
        );

        Ok(Self {
            read_pool,
            write_pool,
            write_mutex: Arc::new(Mutex::new(())),
            write_semaphore: Arc::new(Semaphore::new(config.write_queue_capacity)),
            write_queue_depth: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// Concurrent read-only SQLite pool (`PRAGMA query_only = ON`).
    pub fn read_pool(&self) -> &SqlitePool {
        &self.read_pool
    }

    /// Current number of waiting/active write requests for `K4` metrics.
    pub fn write_queue_depth(&self) -> usize {
        self.write_queue_depth.load(Ordering::Relaxed)
    }

    /// Acquire a serialized atomic SQLite write transaction.
    /// Callers must never hold a `WriteTx` across network, provider, or tool I/O.
    pub async fn begin_write(&self) -> Result<WriteTx> {
        struct QueueDepthGuard<'a>(&'a AtomicUsize);
        impl Drop for QueueDepthGuard<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Relaxed);
            }
        }

        self.write_queue_depth.fetch_add(1, Ordering::Relaxed);
        let _depth_guard = QueueDepthGuard(&self.write_queue_depth);

        let permit = self
            .write_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| CraftoriaError::Internal("write coordinator semaphore closed".into()))?;

        let guard = self.write_mutex.clone().lock_owned().await;
        let tx = self.write_pool.begin().await?;

        Ok(WriteTx {
            tx,
            _guard: guard,
            _permit: permit,
        })
    }

    /// Atomically replace the live SQLite database contents from a verified backup DB file
    /// without unlinking the open inode (`F-05`), preserving read/write pool coherence.
    pub async fn restore_live_from_file(
        &self,
        restored_db_path: &Path,
        target_db_path: &Path,
    ) -> Result<()> {
        let _permit = self
            .write_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| CraftoriaError::Internal("write coordinator semaphore closed".into()))?;
        let _guard = self.write_mutex.clone().lock_owned().await;

        let mut conn = self.write_pool.acquire().await?;

        // 1. Flush WAL and capture a WAL-complete `.pre-restore.bak` snapshot (`0o600`).
        let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE);")
            .execute(&mut *conn)
            .await;
        let bak_path =
            Path::new(&format!("{}.pre-restore.bak", target_db_path.display())).to_path_buf();
        if bak_path.exists() {
            let _ = std::fs::remove_file(&bak_path);
        }
        let escaped_bak = bak_path.to_string_lossy().replace('\'', "''");
        let _ = sqlx::query(&format!("VACUUM INTO '{escaped_bak}'"))
            .execute(&mut *conn)
            .await;
        restrict_db_permissions(&bak_path);

        // 2. Attach restored DB and atomically replace all user tables on the live connection.
        sqlx::query("PRAGMA foreign_keys = OFF;")
            .execute(&mut *conn)
            .await?;
        let escaped_src = restored_db_path.to_string_lossy().replace('\'', "''");
        sqlx::query(&format!("ATTACH DATABASE '{escaped_src}' AS restore_src;"))
            .execute(&mut *conn)
            .await
            .map_err(|e| CraftoriaError::Storage(format!("attach restore DB: {e}")))?;

        let restore_res: Result<()> = async {
            sqlx::query("BEGIN IMMEDIATE;")
                .execute(&mut *conn)
                .await?;

            // Temporarily drop append-only audit triggers inside the transaction so audit_logs can be restored.
            let _ = sqlx::query("DROP TRIGGER IF EXISTS trg_audit_logs_no_delete;")
                .execute(&mut *conn)
                .await;
            let _ = sqlx::query("DROP TRIGGER IF EXISTS trg_audit_logs_no_update;")
                .execute(&mut *conn)
                .await;

            let main_tables: Vec<String> = sqlx::query_scalar(
                r#"
                SELECT name FROM main.sqlite_master
                WHERE type = 'table'
                  AND name NOT LIKE 'sqlite_%'
                  AND name != '_sqlx_migrations'
                  AND name NOT LIKE '%_fts'
                  AND name NOT LIKE '%_fts_%'
                ORDER BY name ASC
                "#,
            )
            .fetch_all(&mut *conn)
            .await?;

            let src_tables: Vec<String> = sqlx::query_scalar(
                r#"
                SELECT name FROM restore_src.sqlite_master
                WHERE type = 'table'
                  AND name NOT LIKE 'sqlite_%'
                  AND name != '_sqlx_migrations'
                  AND name NOT LIKE '%_fts'
                  AND name NOT LIKE '%_fts_%'
                "#,
            )
            .fetch_all(&mut *conn)
            .await?;

            for tbl in &main_tables {
                let q_tbl = tbl.replace('"', "\"\"");
                sqlx::query(&format!("DELETE FROM main.\"{q_tbl}\";"))
                    .execute(&mut *conn)
                    .await?;
            }

            for tbl in &main_tables {
                if !src_tables.iter().any(|s| s == tbl) {
                    continue;
                }
                let q_tbl = tbl.replace('"', "\"\"");
                let main_cols: Vec<String> = sqlx::query_scalar(&format!(
                    "SELECT name FROM pragma_table_info('{q_tbl}', 'main')"
                ))
                .fetch_all(&mut *conn)
                .await?;
                let src_cols: Vec<String> = sqlx::query_scalar(&format!(
                    "SELECT name FROM pragma_table_info('{q_tbl}', 'restore_src')"
                ))
                .fetch_all(&mut *conn)
                .await?;
                let common: Vec<String> = main_cols
                    .into_iter()
                    .filter(|c| src_cols.contains(c))
                    .map(|c| format!("\"{}\"", c.replace('"', "\"\"")))
                    .collect();
                if common.is_empty() {
                    continue;
                }
                let col_list = common.join(", ");
                sqlx::query(&format!(
                    "INSERT INTO main.\"{q_tbl}\" ({col_list}) SELECT {col_list} FROM restore_src.\"{q_tbl}\";"
                ))
                .execute(&mut *conn)
                .await?;
            }

            // Recreate append-only audit_logs triggers (`0010`).
            sqlx::query(
                r#"
                CREATE TRIGGER IF NOT EXISTS trg_audit_logs_no_update
                BEFORE UPDATE ON audit_logs
                BEGIN
                    SELECT RAISE(ABORT, 'audit_logs is append-only and cannot be modified');
                END;
                "#,
            )
            .execute(&mut *conn)
            .await?;
            sqlx::query(
                r#"
                CREATE TRIGGER IF NOT EXISTS trg_audit_logs_no_delete
                BEFORE DELETE ON audit_logs
                BEGIN
                    SELECT RAISE(ABORT, 'audit_logs is append-only and cannot be deleted');
                END;
                "#,
            )
            .execute(&mut *conn)
            .await?;

            // Rebuild FTS5 virtual tables to match restored base rows.
            let _ = sqlx::query("INSERT INTO memories_fts(memories_fts) VALUES('rebuild');")
                .execute(&mut *conn)
                .await;
            let _ = sqlx::query("INSERT INTO skills_fts(skills_fts) VALUES('rebuild');")
                .execute(&mut *conn)
                .await;

            sqlx::query("COMMIT;").execute(&mut *conn).await?;
            Ok(())
        }
        .await;

        if restore_res.is_err() {
            let _ = sqlx::query("ROLLBACK;").execute(&mut *conn).await;
        }
        let _ = sqlx::query("DETACH DATABASE restore_src;")
            .execute(&mut *conn)
            .await;
        let _ = sqlx::query("PRAGMA foreign_keys = ON;")
            .execute(&mut *conn)
            .await;
        let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE);")
            .execute(&mut *conn)
            .await;

        restore_res
    }

    /// Lightweight health probe (`GET /health`, `K8`).
    pub async fn ping(&self) -> Result<()> {
        let _: (i64,) = sqlx::query_as("SELECT 1;")
            .fetch_one(&self.read_pool)
            .await?;
        Ok(())
    }

    /// Run passive WAL checkpoint cleanly without blocking readers.
    pub async fn checkpoint_passive(&self) -> Result<()> {
        let _guard = self.write_mutex.lock().await;
        sqlx::query("PRAGMA wal_checkpoint(PASSIVE);")
            .execute(&self.write_pool)
            .await?;
        Ok(())
    }

    /// Execute WAL-safe consistent snapshot via `VACUUM INTO` (`L4`, `M9`).
    pub async fn vacuum_into(&self, dest: &Path) -> Result<()> {
        let _guard = self.write_mutex.lock().await;
        let escaped = dest.to_string_lossy().replace('\'', "''");
        let sql = format!("VACUUM INTO '{escaped}'");
        sqlx::query(&sql).execute(&self.write_pool).await?;
        Ok(())
    }

    /// Graceful shutdown: wait for active writers, truncate WAL, and close pools.
    pub async fn shutdown(&self) {
        let _guard = self.write_mutex.lock().await;
        if let Err(e) = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE);")
            .execute(&self.write_pool)
            .await
        {
            debug!(error = %e, "WAL truncate on shutdown returned error");
        }
        self.read_pool.close().await;
        self.write_pool.close().await;
    }
}

fn base_connect_options(path: &Path, busy_timeout_ms: u64) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_millis(busy_timeout_ms))
}

fn ensure_db_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            CraftoriaError::Internal(format!(
                "failed to create database directory {}: {e}",
                parent.display()
            ))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    Ok(())
}

fn restrict_db_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.exists() {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
    }
}

// ============================================================================
// Category B `SqliteStorage` — supports both shared `Database` and standalone connect
// ============================================================================

/// Configuration for standalone SQLite WAL connection pooling and serialized write coordination.
#[derive(Debug, Clone)]
pub struct SqliteStorageConfig {
    pub database_path_or_url: String,
    pub read_pool_max_connections: u32,
    pub busy_timeout_ms: u64,
    pub write_queue_capacity: usize,
}

impl Default for SqliteStorageConfig {
    fn default() -> Self {
        Self {
            database_path_or_url: "craftoria.db".to_owned(),
            read_pool_max_connections: 8,
            busy_timeout_ms: 5_000,
            write_queue_capacity: 256,
        }
    }
}

impl SqliteStorageConfig {
    pub fn for_file(path: impl AsRef<Path>) -> Self {
        Self {
            database_path_or_url: path.as_ref().to_string_lossy().into_owned(),
            ..Self::default()
        }
    }

    pub fn in_memory() -> Self {
        Self {
            database_path_or_url: ":memory:".to_owned(),
            read_pool_max_connections: 1,
            ..Self::default()
        }
    }

    fn is_in_memory(&self) -> bool {
        self.database_path_or_url == ":memory:" || self.database_path_or_url.contains("mode=memory")
    }
}

type BoxWriteFn = Box<
    dyn for<'c> FnOnce(
            &'c mut Transaction<'_, Sqlite>,
        ) -> Pin<
            Box<dyn Future<Output = std::result::Result<(), CraftoriaError>> + Send + 'c>,
        > + Send,
>;

enum WriteCommand {
    Execute {
        op: BoxWriteFn,
        reply: oneshot::Sender<std::result::Result<(), CraftoriaError>>,
    },
    Shutdown {
        reply: oneshot::Sender<std::result::Result<(), CraftoriaError>>,
    },
}

#[derive(Clone)]
enum StorageBackend {
    Shared(Database),
    Standalone {
        read_pool: SqlitePool,
        write_tx: mpsc::Sender<WriteCommand>,
        writer_handle: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
        is_in_memory: bool,
    },
}

/// SQLite persistence layer used by Category B (`MemoryRepository`).
/// Can wrap a shared `Database` (single write coordinator for the whole monolith) or
/// connect standalone (used by Category B unit/integration tests).
#[derive(Clone)]
pub struct SqliteStorage {
    backend: StorageBackend,
}

impl std::fmt::Debug for SqliteStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.backend {
            StorageBackend::Shared(_) => f
                .debug_struct("SqliteStorage")
                .field("mode", &"shared")
                .finish(),
            StorageBackend::Standalone { is_in_memory, .. } => f
                .debug_struct("SqliteStorage")
                .field("mode", &"standalone")
                .field("is_in_memory", is_in_memory)
                .finish(),
        }
    }
}

impl SqliteStorage {
    /// Wrap the shared `Database` coordinator so Category A and Category B share one
    /// SQLite read pool and one serialized write lock.
    pub fn from_database(db: Database) -> Self {
        Self {
            backend: StorageBackend::Shared(db),
        }
    }

    pub async fn connect(config: SqliteStorageConfig) -> std::result::Result<Self, CraftoriaError> {
        let is_in_memory = config.is_in_memory();
        let busy_timeout = Duration::from_millis(config.busy_timeout_ms);

        let mut write_opts = if config.database_path_or_url.starts_with("sqlite:") {
            SqliteConnectOptions::from_str(&config.database_path_or_url)?
        } else {
            SqliteConnectOptions::new().filename(&config.database_path_or_url)
        };

        write_opts = write_opts
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(busy_timeout)
            .synchronous(SqliteSynchronous::Normal);

        if !is_in_memory {
            write_opts = write_opts.journal_mode(SqliteJournalMode::Wal);
        }

        let write_pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(write_opts)
            .await?;

        let check: String = sqlx::query_scalar("PRAGMA quick_check;")
            .fetch_one(&write_pool)
            .await?;
        if check != "ok" {
            return Err(CraftoriaError::Storage(format!(
                "SQLite PRAGMA quick_check failed: {check}"
            )));
        }

        MIGRATOR
            .run(&write_pool)
            .await
            .map_err(|e| CraftoriaError::Storage(format!("migration failed: {e}")))?;

        let read_pool = if is_in_memory {
            write_pool.clone()
        } else {
            let mut read_opts = if config.database_path_or_url.starts_with("sqlite:") {
                SqliteConnectOptions::from_str(&config.database_path_or_url)?
            } else {
                SqliteConnectOptions::new().filename(&config.database_path_or_url)
            };
            read_opts = read_opts
                .create_if_missing(false)
                .foreign_keys(true)
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Normal)
                .busy_timeout(busy_timeout);

            SqlitePoolOptions::new()
                .max_connections(config.read_pool_max_connections.max(1))
                .after_connect(|conn, _meta| {
                    Box::pin(async move {
                        conn.execute("PRAGMA foreign_keys = ON; PRAGMA query_only = ON;")
                            .await?;
                        Ok(())
                    })
                })
                .connect_with(read_opts)
                .await?
        };

        let (tx, mut rx) = mpsc::channel::<WriteCommand>(config.write_queue_capacity.max(8));
        let actor_pool = write_pool.clone();

        let handle = tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    WriteCommand::Execute { op, reply } => {
                        let res = async {
                            let mut tx_handle = actor_pool
                                .begin()
                                .await
                                .map_err(|e| CraftoriaError::Storage(e.to_string()))?;
                            match op(&mut tx_handle).await {
                                Ok(()) => {
                                    tx_handle
                                        .commit()
                                        .await
                                        .map_err(|e| CraftoriaError::Storage(e.to_string()))?;
                                    Ok(())
                                }
                                Err(err) => {
                                    let _ = tx_handle.rollback().await;
                                    Err(err)
                                }
                            }
                        }
                        .await;
                        let _ = reply.send(res);
                    }
                    WriteCommand::Shutdown { reply } => {
                        let res = if !is_in_memory {
                            sqlx::query("PRAGMA wal_checkpoint(TRUNCATE);")
                                .execute(&actor_pool)
                                .await
                                .map(|_| ())
                                .map_err(|e| CraftoriaError::Storage(e.to_string()))
                        } else {
                            Ok(())
                        };
                        actor_pool.close().await;
                        let _ = reply.send(res);
                        break;
                    }
                }
            }
        });

        tracing::info!(
            in_memory = is_in_memory,
            read_conns = config.read_pool_max_connections,
            "SQLite storage initialized"
        );

        Ok(Self {
            backend: StorageBackend::Standalone {
                read_pool,
                write_tx: tx,
                writer_handle: Arc::new(Mutex::new(Some(handle))),
                is_in_memory,
            },
        })
    }

    pub fn read_pool(&self) -> &SqlitePool {
        match &self.backend {
            StorageBackend::Shared(db) => db.read_pool(),
            StorageBackend::Standalone { read_pool, .. } => read_pool,
        }
    }

    /// Executes an atomic write transaction on the serialized write coordinator.
    pub async fn write_tx<F, R>(&self, op: F) -> std::result::Result<R, CraftoriaError>
    where
        F: for<'c> FnOnce(
                &'c mut Transaction<'_, Sqlite>,
            ) -> Pin<
                Box<dyn Future<Output = std::result::Result<R, CraftoriaError>> + Send + 'c>,
            > + Send
            + 'static,
        R: Send + 'static,
    {
        match &self.backend {
            StorageBackend::Shared(db) => {
                let mut tx = db.begin_write().await?;
                match op(&mut tx.tx).await {
                    Ok(val) => {
                        tx.commit().await?;
                        Ok(val)
                    }
                    Err(err) => {
                        let _ = tx.rollback().await;
                        Err(err)
                    }
                }
            }
            StorageBackend::Standalone { write_tx, .. } => {
                let result_slot: Arc<Mutex<Option<R>>> = Arc::new(Mutex::new(None));
                let result_slot_inner = Arc::clone(&result_slot);

                let wrapped: BoxWriteFn = Box::new(move |tx| {
                    Box::pin(async move {
                        let value = op(tx).await?;
                        let mut guard = result_slot_inner.lock().await;
                        *guard = Some(value);
                        Ok(())
                    })
                });

                let (reply_tx, reply_rx) = oneshot::channel();
                write_tx
                    .send(WriteCommand::Execute {
                        op: wrapped,
                        reply: reply_tx,
                    })
                    .await
                    .map_err(|_| {
                        CraftoriaError::Storage("write coordinator channel closed".to_owned())
                    })?;

                let status = reply_rx.await.map_err(|_| {
                    CraftoriaError::Storage("write coordinator dropped reply".to_owned())
                })?;
                status?;

                let mut guard = result_slot.lock().await;
                guard.take().ok_or_else(|| {
                    CraftoriaError::Internal(
                        "write transaction completed without result value".to_owned(),
                    )
                })
            }
        }
    }

    /// Drains pending writes, checkpoints WAL (`TRUNCATE`), and closes pools cleanly.
    pub async fn shutdown(&self) -> std::result::Result<(), CraftoriaError> {
        match &self.backend {
            StorageBackend::Shared(db) => {
                db.shutdown().await;
                Ok(())
            }
            StorageBackend::Standalone {
                read_pool,
                write_tx,
                writer_handle,
                ..
            } => {
                let (reply_tx, reply_rx) = oneshot::channel();
                if write_tx
                    .send(WriteCommand::Shutdown { reply: reply_tx })
                    .await
                    .is_ok()
                    && let Ok(res) = reply_rx.await
                {
                    res?;
                }
                if let Some(handle) = writer_handle.lock().await.take() {
                    let _ = handle.await;
                }
                read_pool.close().await;
                Ok(())
            }
        }
    }
}
