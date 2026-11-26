use chrono::{DateTime, SecondsFormat, Utc};
use uuid::Uuid;

use super::error::CraftoriaError;

/// Generate a time-ordered UUIDv7 string for primary keys and correlation IDs.
pub fn new_id() -> String {
    Uuid::now_v7().to_string()
}

/// Alias for `new_id()` used by Category B (`CRAFTORIA-DATABASE-SCHEMA.md` Section 11.1).
pub fn new_uuid() -> String {
    new_id()
}

/// Validate a resource identifier (UUID or safe alphanumeric/dash/underscore ID).
pub fn is_valid_identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Format current UTC timestamp in ISO-8601 (`YYYY-MM-DDTHH:MM:SS.sssZ`).
pub fn now_utc_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Alias for `now_utc_iso()`.
pub fn now_utc_rfc3339() -> String {
    now_utc_iso()
}

/// Parses and validates an ISO-8601 UTC timestamp string.
pub fn parse_utc_timestamp(raw: &str) -> Result<DateTime<Utc>, CraftoriaError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|_| {
            CraftoriaError::validation_field(
                "INVALID_TIMESTAMP",
                "timestamp",
                "must be a valid RFC3339 / ISO-8601 UTC timestamp",
                "Invalid timestamp format.",
            )
        })
}
