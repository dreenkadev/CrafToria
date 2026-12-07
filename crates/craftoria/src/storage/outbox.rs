use std::time::Duration;

use sqlx::SqliteConnection;
use tokio_util::sync::CancellationToken;

use crate::core::error::Result;
use crate::events::EventEnvelope;
use crate::storage::Database;

/// Default maximum retained processed rows in `system_events` outbox (`F-19`).
pub const OUTBOX_MAX_RETAINED_ROWS: i64 = 25_000;

/// Persist a domain event into the `system_events` transactional outbox inside the
/// same SQLite transaction as the state change (`CRAFTORIA-TECHNICAL-ARCHITECTURE` Section 11).
pub async fn insert_outbox_event(
    conn: &mut SqliteConnection,
    envelope: &EventEnvelope,
) -> Result<()> {
    let payload_json = serde_json::to_string(&envelope.payload).map_err(|e| {
        crate::core::CraftoriaError::Internal(format!("serialize event payload: {e}"))
    })?;

    sqlx::query(
        r#"
        INSERT INTO system_events (
            event_id,
            event_type,
            source_domain,
            aggregate_id,
            schema_version,
            payload_json,
            correlation_id,
            causation_id,
            delivery_status,
            created_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?)
        "#,
    )
    .bind(&envelope.event_id)
    .bind(&envelope.event_type)
    .bind(envelope.source_domain.as_str())
    .bind(&envelope.aggregate_id)
    .bind(envelope.event_version as i64)
    .bind(payload_json)
    .bind(&envelope.correlation_id)
    .bind(&envelope.causation_id)
    .bind(&envelope.occurred_at)
    .execute(conn)
    .await?;

    Ok(())
}

/// Process pending outbox entries (marking committed rows `processed`) and prune
/// oldest processed rows beyond `max_retained` so `system_events` stays bounded (`F-19`).
pub async fn sweep_and_prune_outbox(db: &Database, max_retained: i64) -> Result<(u64, u64)> {
    let mut tx = db.begin_write().await?;
    let marked = sqlx::query(
        r#"
        UPDATE system_events
        SET delivery_status = 'processed'
        WHERE event_id IN (
            SELECT event_id FROM system_events
            WHERE delivery_status = 'pending'
            ORDER BY created_at ASC
            LIMIT 500
        )
        "#,
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();

    let pruned = sqlx::query(
        r#"
        DELETE FROM system_events
        WHERE delivery_status = 'processed'
          AND event_id NOT IN (
              SELECT event_id FROM system_events
              WHERE delivery_status = 'processed'
              ORDER BY created_at DESC
              LIMIT ?
          )
        "#,
    )
    .bind(max_retained.max(100))
    .execute(&mut *tx)
    .await?
    .rows_affected();

    tx.commit().await?;
    Ok((marked, pruned))
}

/// Spawn periodic outbox sweeper/pruner tied to `shutdown` (`F-19`).
pub fn spawn_outbox_maintenance(db: Database, shutdown: CancellationToken) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                _ = interval.tick() => {
                    if let Err(err) = sweep_and_prune_outbox(&db, OUTBOX_MAX_RETAINED_ROWS).await {
                        tracing::debug!(error = %err, "outbox maintenance sweep skipped");
                    }
                }
            }
        }
    });
}
