use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Executor, Sqlite, SqlitePool, Transaction};
use tokio::sync::{mpsc, oneshot, Mutex};

use crate::core::CraftoriaError;

static MIGRATOR: Migrator = sqlx::migrate!("../../migrations");

/// Configuration for SQLite WAL connection pooling and serialized write coordination.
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
        self.database_path_or_url == ":memory:"
            || self.database_path_or_url.contains("mode=memory")
    }
}

type BoxWriteFn = Box<
    dyn for<'c> FnOnce(
            &'c mut Transaction<'_, Sqlite>,
        ) -> Pin<Box<dyn Future<Output = Result<(), CraftoriaError>> + Send + 'c>>
        + Send,
>;

enum WriteCommand {
    Execute {
        op: BoxWriteFn,
        reply: oneshot::Sender<Result<(), CraftoriaError>>,
    },
    Shutdown {
        reply: oneshot::Sender<Result<(), CraftoriaError>>,
    },
}

/// SQLite persistence layer enforcing WAL mode, foreign keys, forward migrations,
/// concurrent read pool, and a serialized Tokio write coordinator (`TECHNICAL-ARCHITECTURE` Section 10.1).
#[derive(Clone)]
pub struct SqliteStorage {
    read_pool: SqlitePool,
    write_tx: mpsc::Sender<WriteCommand>,
    writer_handle: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    is_in_memory: bool,
}

impl std::fmt::Debug for SqliteStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteStorage")
            .field("is_in_memory", &self.is_in_memory)
            .finish()
    }
}

impl SqliteStorage {
    pub async fn connect(config: SqliteStorageConfig) -> Result<Self, CraftoriaError> {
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

        // Startup integrity quick_check + forward SQLx migrations (`DATABASE-SCHEMA` Section 22 & 26).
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
            // Single shared connection for :memory: databases so reader sees writer state.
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
                            let mut tx_handle = actor_pool.begin().await.map_err(CraftoriaError::from)?;
                            match op(&mut tx_handle).await {
                                Ok(()) => {
                                    tx_handle.commit().await.map_err(CraftoriaError::from)?;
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
                                .map_err(CraftoriaError::from)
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
            read_pool,
            write_tx: tx,
            writer_handle: Arc::new(Mutex::new(Some(handle))),
            is_in_memory,
        })
    }

    pub fn read_pool(&self) -> &SqlitePool {
        &self.read_pool
    }

    /// Executes an atomic write transaction on the serialized write coordinator.
    pub async fn write_tx<F, R>(&self, op: F) -> Result<R, CraftoriaError>
    where
        F: for<'c> FnOnce(
                &'c mut Transaction<'_, Sqlite>,
            ) -> Pin<Box<dyn Future<Output = Result<R, CraftoriaError>> + Send + 'c>>
            + Send
            + 'static,
        R: Send + 'static,
    {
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
        self.write_tx
            .send(WriteCommand::Execute {
                op: wrapped,
                reply: reply_tx,
            })
            .await
            .map_err(|_| CraftoriaError::Storage("write coordinator channel closed".to_owned()))?;

        let status = reply_rx
            .await
            .map_err(|_| CraftoriaError::Storage("write coordinator dropped reply".to_owned()))?;
        status?;

        let mut guard = result_slot.lock().await;
        guard.take().ok_or_else(|| {
            CraftoriaError::Internal("write transaction completed without result value".to_owned())
        })
    }

    /// Drains pending writes, checkpoints WAL (`TRUNCATE`), and closes pools cleanly.
    pub async fn shutdown(&self) -> Result<(), CraftoriaError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .write_tx
            .send(WriteCommand::Shutdown { reply: reply_tx })
            .await
            .is_ok()
        {
            if let Ok(res) = reply_rx.await {
                res?;
            }
        }
        if let Some(handle) = self.writer_handle.lock().await.take() {
            let _ = handle.await;
        }
        self.read_pool.close().await;
        Ok(())
    }
}
