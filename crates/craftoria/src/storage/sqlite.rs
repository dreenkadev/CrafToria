use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Sqlite, SqliteConnection, SqlitePool, Transaction};
use tokio::sync::{Mutex, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};
use tracing::{debug, info};

use crate::core::config::DatabaseConfig;
use crate::core::error::{CraftoriaError, Result};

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

        let write_opts = base_connect_options(&config.path, config.busy_timeout_ms)
            .create_if_missing(true);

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

        sqlx::migrate!("../../migrations")
            .run(&write_pool)
            .await
            .map_err(|e| CraftoriaError::Internal(format!("migration failed: {e}")))?;

        restrict_db_permissions(&config.path);

        let read_opts = base_connect_options(&config.path, config.busy_timeout_ms)
            .create_if_missing(false);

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
        self.write_queue_depth.fetch_add(1, Ordering::Relaxed);
        let permit_res = self.write_semaphore.clone().acquire_owned().await;
        let permit = match permit_res {
            Ok(p) => p,
            Err(_) => {
                self.write_queue_depth.fetch_sub(1, Ordering::Relaxed);
                return Err(CraftoriaError::Internal(
                    "write coordinator semaphore closed".into(),
                ));
            }
        };

        let guard = self.write_mutex.clone().lock_owned().await;
        let tx = match self.write_pool.begin().await {
            Ok(tx) => tx,
            Err(e) => {
                self.write_queue_depth.fetch_sub(1, Ordering::Relaxed);
                return Err(e.into());
            }
        };
        self.write_queue_depth.fetch_sub(1, Ordering::Relaxed);

        Ok(WriteTx {
            tx,
            _guard: guard,
            _permit: permit,
        })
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
