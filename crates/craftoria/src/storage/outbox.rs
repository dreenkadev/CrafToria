use sqlx::SqliteConnection;

use crate::core::error::Result;
use crate::events::EventEnvelope;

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
