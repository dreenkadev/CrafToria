use tracing_subscriber::EnvFilter;

/// Initialize structured `tracing` subscriber (`K1`/`K2`).
pub fn init_tracing(json_logs: bool) {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("craftoria=info,tower_http=info,sqlx=warn"));

    let builder = tracing_subscriber::fmt().with_env_filter(filter);

    if json_logs {
        let _ = builder.json().try_init();
    } else {
        let _ = builder.compact().try_init();
    }
}
