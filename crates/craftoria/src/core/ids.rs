use chrono::{DateTime, SecondsFormat, Utc};
use uuid::Uuid;

use super::error::CraftoriaError;

/// Generates a time-ordered UUIDv7 string identifier per `CRAFTORIA-DATABASE-SCHEMA.md` Section 11.1.
pub fn new_uuid() -> String {
    Uuid::now_v7().to_string()
}

/// Formats the current UTC timestamp in ISO-8601 `YYYY-MM-DDTHH:MM:SS.sssZ` format.
pub fn now_utc_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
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
