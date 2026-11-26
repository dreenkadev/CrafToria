use uuid::Uuid;

/// Generate a time-ordered UUIDv7 string for primary keys and correlation IDs.
pub fn new_id() -> String {
    Uuid::now_v7().to_string()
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
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}
