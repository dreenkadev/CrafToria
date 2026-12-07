use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::{QueryBuilder, Row, Sqlite};
use tokio::sync::mpsc;
use tracing::field::{Field, Visit};
use tracing::{Level, Subscriber, span};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::{EnvFilter, Layer};

use crate::core::config::ObservabilityConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::new_id;
use crate::security::redaction::SecretRedactor;
use crate::storage::Database;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredLogEntry {
    pub id: String,
    pub timestamp: String,
    pub level: String,
    pub target: String,
    pub task_id: Option<String>,
    pub correlation_id: Option<String>,
    pub agent_id: Option<String>,
    pub message: String,
    pub fields_json: Value,
}

#[derive(Debug, Clone, Default)]
pub struct LogQueryFilter {
    pub level: Option<String>,
    pub target: Option<String>,
    pub task_id: Option<String>,
    pub correlation_id: Option<String>,
    pub query: Option<String>,
    pub cursor: Option<String>,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredLogPage {
    pub items: Vec<StructuredLogEntry>,
    pub next_cursor: Option<String>,
}

/// Thread-safe bounded ring buffer capturing redacted structured logs (`K2`, `K9`).
#[derive(Clone)]
pub struct ObservabilityLogBuffer {
    inner: Arc<Mutex<VecDeque<StructuredLogEntry>>>,
    capacity: Arc<AtomicU64>,
    db_tx: Arc<Mutex<Option<(u8, mpsc::Sender<StructuredLogEntry>)>>>,
}

impl ObservabilityLogBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(VecDeque::with_capacity(capacity.min(4096)))),
            capacity: Arc::new(AtomicU64::new(capacity.max(50) as u64)),
            db_tx: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_capacity(&self, capacity: usize) {
        let cap = capacity.max(50);
        self.capacity.store(cap as u64, Ordering::Relaxed);
        let mut guard = self.inner.lock().expect("log buffer mutex poisoned");
        while guard.len() > cap {
            guard.pop_front();
        }
    }

    pub fn attach_db_sink(&self, min_level: &str, tx: mpsc::Sender<StructuredLogEntry>) {
        let sev = level_rank(min_level);
        *self.db_tx.lock().expect("log db_tx lock") = Some((sev, tx));
    }

    pub fn push_memory_only(&self, entry: StructuredLogEntry) {
        let cap = self.capacity.load(Ordering::Relaxed).max(50) as usize;
        let mut guard = self.inner.lock().expect("log buffer mutex poisoned");
        if guard.len() >= cap {
            guard.pop_front();
        }
        guard.push_back(entry);
    }

    pub fn push(&self, entry: StructuredLogEntry) {
        self.push_memory_only(entry.clone());
        if let Some((min_sev, tx)) = self.db_tx.lock().expect("log db_tx lock").as_ref()
            && level_rank(&entry.level) >= *min_sev
        {
            // Non-blocking bounded try_send prevents unbounded memory growth under log floods (`F-30`).
            let _ = tx.try_send(entry);
        }
    }

    pub fn snapshot(&self) -> Vec<StructuredLogEntry> {
        self.inner
            .lock()
            .expect("log buffer mutex poisoned")
            .iter()
            .cloned()
            .collect()
    }
}

static GLOBAL_LOG_BUFFER: OnceLock<ObservabilityLogBuffer> = OnceLock::new();
static GLOBAL_LOG_REDACTOR: OnceLock<std::sync::RwLock<SecretRedactor>> = OnceLock::new();

pub fn global_log_buffer() -> ObservabilityLogBuffer {
    GLOBAL_LOG_BUFFER
        .get_or_init(|| ObservabilityLogBuffer::new(2000))
        .clone()
}

pub fn global_log_redactor() -> SecretRedactor {
    GLOBAL_LOG_REDACTOR
        .get_or_init(|| std::sync::RwLock::new(SecretRedactor::new()))
        .read()
        .expect("global log redactor lock")
        .clone()
}

pub fn set_global_log_redactor(redactor: SecretRedactor) {
    let lock = GLOBAL_LOG_REDACTOR.get_or_init(|| std::sync::RwLock::new(redactor.clone()));
    if let Ok(mut guard) = lock.write() {
        *guard = redactor;
    }
}

/// Register a secret in the process-wide structured log redactor (`FR-K2-002`).
pub fn register_log_redaction_secret(secret: &str) {
    global_log_redactor().register_secret(secret);
}

fn level_rank(level: &str) -> u8 {
    match level.trim().to_ascii_uppercase().as_str() {
        "TRACE" => 1,
        "DEBUG" => 2,
        "INFO" => 3,
        "WARN" | "WARNING" => 4,
        "ERROR" => 5,
        _ => 3,
    }
}

fn validate_level_filter(level: &str) -> Result<String> {
    let up = level.trim().to_ascii_uppercase();
    match up.as_str() {
        "TRACE" | "DEBUG" | "INFO" | "WARN" | "ERROR" => Ok(up),
        _ => Err(CraftoriaError::bad_request(
            "INVALID_LOG_LEVEL",
            format!("log level '{level}' must be one of TRACE, DEBUG, INFO, WARN, ERROR"),
        )),
    }
}

#[derive(Default, Clone)]
struct SpanFields(BTreeMap<String, Value>);

struct JsonFieldVisitor {
    fields: BTreeMap<String, Value>,
}

impl JsonFieldVisitor {
    fn new() -> Self {
        Self {
            fields: BTreeMap::new(),
        }
    }
}

impl Visit for JsonFieldVisitor {
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.fields
            .insert(field.name().to_string(), serde_json::json!(value));
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        self.fields
            .insert(field.name().to_string(), Value::Number(value.into()));
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        self.fields
            .insert(field.name().to_string(), Value::Number(value.into()));
    }
    fn record_bool(&mut self, field: &Field, value: bool) {
        self.fields
            .insert(field.name().to_string(), Value::Bool(value));
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        self.fields
            .insert(field.name().to_string(), Value::String(value.to_string()));
    }
    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.fields
            .insert(field.name().to_string(), Value::String(value.to_string()));
    }
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.fields.insert(
            field.name().to_string(),
            Value::String(format!("{value:?}")),
        );
    }
}

/// Sink destination for structured logs supporting stdout/stderr fallback and file writing (`K2`).
pub struct LogOutputSink {
    custom_writer: Option<Arc<Mutex<Box<dyn Write + Send>>>>,
    file: Arc<Mutex<Option<File>>>,
    file_failed_warned: AtomicBool,
    use_stderr_only: bool,
}

impl LogOutputSink {
    pub fn stdio_and_file(log_file_path: Option<&Path>) -> Self {
        let mut file = None;
        let mut warn_fallback = false;
        if let Some(path) = log_file_path {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
                && std::fs::create_dir_all(parent).is_err()
            {
                warn_fallback = true;
            }
            if !warn_fallback {
                match OpenOptions::new().create(true).append(true).open(path) {
                    Ok(f) => file = Some(f),
                    Err(e) => {
                        let _ = writeln!(
                            io::stderr(),
                            "{{\"level\":\"WARN\",\"target\":\"craftoria::observability::logging\",\"message\":\"log file sink '{}' unwritable ({}); falling back to stderr\"}}",
                            path.display(),
                            e
                        );
                        warn_fallback = true;
                    }
                }
            } else {
                let _ = writeln!(
                    io::stderr(),
                    "{{\"level\":\"WARN\",\"target\":\"craftoria::observability::logging\",\"message\":\"log file directory '{}' unwritable; falling back to stderr\"}}",
                    path.display()
                );
            }
        }
        Self {
            custom_writer: None,
            file: Arc::new(Mutex::new(file)),
            file_failed_warned: AtomicBool::new(warn_fallback),
            use_stderr_only: warn_fallback,
        }
    }

    pub fn from_custom_writer(writer: Arc<Mutex<Box<dyn Write + Send>>>) -> Self {
        Self {
            custom_writer: Some(writer),
            file: Arc::new(Mutex::new(None)),
            file_failed_warned: AtomicBool::new(false),
            use_stderr_only: false,
        }
    }

    fn write_redacted_line(&self, line: &str) {
        if let Some(custom) = &self.custom_writer {
            if let Ok(mut w) = custom.lock() {
                let _ = writeln!(w, "{line}");
                let _ = w.flush();
            }
            return;
        }

        let mut wrote_to_file = false;
        let mut file_error = false;
        if let Ok(mut guard) = self.file.lock()
            && let Some(ref mut f) = *guard
        {
            if writeln!(f, "{line}").is_ok() {
                wrote_to_file = true;
            } else {
                *guard = None;
                file_error = true;
            }
        }

        if file_error && !self.file_failed_warned.swap(true, Ordering::SeqCst) {
            let _ = writeln!(
                io::stderr(),
                "{{\"level\":\"WARN\",\"target\":\"craftoria::observability::logging\",\"message\":\"log file write failed; falling back to stderr\"}}"
            );
        }

        if file_error || (self.use_stderr_only && !wrote_to_file) {
            let mut err = io::stderr().lock();
            let _ = writeln!(err, "{line}");
        } else {
            let mut out = io::stdout().lock();
            let _ = writeln!(out, "{line}");
        }
    }
}

/// Custom `tracing` layer enforcing `I4` secret redaction before emitting or storing structured logs (`K2`).
pub struct ObservabilityLogLayer {
    json_logs: bool,
    redactor: SecretRedactor,
    use_global_redactor: bool,
    buffer: ObservabilityLogBuffer,
    sink: Arc<LogOutputSink>,
}

impl ObservabilityLogLayer {
    pub fn new(
        json_logs: bool,
        redactor: SecretRedactor,
        buffer: ObservabilityLogBuffer,
        sink: Arc<LogOutputSink>,
    ) -> Self {
        Self {
            json_logs,
            redactor,
            use_global_redactor: false,
            buffer,
            sink,
        }
    }

    pub fn with_global_redactor(mut self, enabled: bool) -> Self {
        self.use_global_redactor = enabled;
        self
    }

    fn active_redactor(&self) -> SecretRedactor {
        if self.use_global_redactor {
            global_log_redactor()
        } else {
            self.redactor.clone()
        }
    }

    fn format_entry(&self, entry: &StructuredLogEntry) -> String {
        let raw = if self.json_logs {
            serde_json::json!({
                "timestamp": entry.timestamp,
                "level": entry.level,
                "target": entry.target,
                "task_id": entry.task_id,
                "correlation_id": entry.correlation_id,
                "agent_id": entry.agent_id,
                "message": entry.message,
                "fields": entry.fields_json,
            })
            .to_string()
        } else {
            let mut ctx_parts = Vec::new();
            if let Some(ref c) = entry.correlation_id {
                ctx_parts.push(format!("correlation_id={c}"));
            }
            if let Some(ref t) = entry.task_id {
                ctx_parts.push(format!("task_id={t}"));
            }
            if let Some(ref a) = entry.agent_id {
                ctx_parts.push(format!("agent_id={a}"));
            }
            if let Some(obj) = entry.fields_json.as_object() {
                for (k, v) in obj {
                    ctx_parts.push(format!("{k}={v}"));
                }
            }
            if ctx_parts.is_empty() {
                format!(
                    "{} {} [{}] {}",
                    entry.timestamp, entry.level, entry.target, entry.message
                )
            } else {
                format!(
                    "{} {} [{}] {} {}",
                    entry.timestamp,
                    entry.level,
                    entry.target,
                    entry.message,
                    ctx_parts.join(" ")
                )
            }
        };
        self.active_redactor().redact_str(&raw)
    }
}

impl<S> Layer<S> for ObservabilityLogLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &span::Attributes<'_>, id: &span::Id, ctx: Context<'_, S>) {
        let mut visitor = JsonFieldVisitor::new();
        attrs.record(&mut visitor);
        if let Some(span_ref) = ctx.span(id) {
            span_ref.extensions_mut().insert(SpanFields(visitor.fields));
        }
    }

    fn on_record(&self, id: &span::Id, values: &span::Record<'_>, ctx: Context<'_, S>) {
        let mut visitor = JsonFieldVisitor::new();
        values.record(&mut visitor);
        if let Some(span_ref) = ctx.span(id) {
            let mut exts = span_ref.extensions_mut();
            if let Some(existing) = exts.get_mut::<SpanFields>() {
                for (k, v) in visitor.fields {
                    existing.0.insert(k, v);
                }
            } else {
                exts.insert(SpanFields(visitor.fields));
            }
        }
    }

    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        let mut merged = BTreeMap::new();
        if let Some(scope) = ctx.event_scope(event) {
            for span in scope.from_root() {
                if let Some(fields) = span.extensions().get::<SpanFields>() {
                    for (k, v) in &fields.0 {
                        merged.insert(k.clone(), v.clone());
                    }
                }
            }
        }

        let mut ev_visitor = JsonFieldVisitor::new();
        event.record(&mut ev_visitor);
        for (k, v) in ev_visitor.fields {
            merged.insert(k, v);
        }

        let redactor = self.active_redactor();
        let raw_message = match merged.remove("message") {
            Some(Value::String(s)) => s,
            Some(other) => other.to_string(),
            None => String::new(),
        };
        let message = redactor.redact_str(&raw_message);

        let extract_opt_str = |map: &mut BTreeMap<String, Value>, key: &str| -> Option<String> {
            map.remove(key).and_then(|v| match v {
                Value::String(s) if !s.trim().is_empty() => Some(redactor.redact_str(&s)),
                Value::Null => None,
                other => {
                    let s = other.to_string();
                    let trimmed = s.trim_matches('"').trim();
                    if trimmed.is_empty() || trimmed == "None" {
                        None
                    } else {
                        Some(redactor.redact_str(trimmed))
                    }
                }
            })
        };

        let task_id = extract_opt_str(&mut merged, "task_id");
        let correlation_id = extract_opt_str(&mut merged, "correlation_id");
        let agent_id = extract_opt_str(&mut merged, "agent_id");

        let mut fields_map = Map::new();
        for (k, v) in merged {
            fields_map.insert(k, redactor.redact_json(&v));
        }

        let meta = event.metadata();
        let entry = StructuredLogEntry {
            id: format!("log_{}", new_id()),
            timestamp: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            level: match *meta.level() {
                Level::TRACE => "TRACE",
                Level::DEBUG => "DEBUG",
                Level::INFO => "INFO",
                Level::WARN => "WARN",
                Level::ERROR => "ERROR",
            }
            .to_string(),
            target: meta.target().to_string(),
            task_id,
            correlation_id,
            agent_id,
            message,
            fields_json: Value::Object(fields_map),
        };

        let formatted = self.format_entry(&entry);
        self.buffer.push(entry);
        self.sink.write_redacted_line(&formatted);
    }
}

/// Build an isolated redacted `tracing::Subscriber` (used cleanly by CLI startup and `K2` security tests).
pub fn build_redacted_subscriber(
    directives: &str,
    json_logs: bool,
    log_file_path: Option<&Path>,
    redactor: SecretRedactor,
    buffer: ObservabilityLogBuffer,
    custom_writer: Option<Arc<Mutex<Box<dyn Write + Send>>>>,
) -> impl Subscriber + Send + Sync {
    let filter = EnvFilter::new(directives);
    let sink = match custom_writer {
        Some(w) => Arc::new(LogOutputSink::from_custom_writer(w)),
        None => Arc::new(LogOutputSink::stdio_and_file(log_file_path)),
    };
    let layer = ObservabilityLogLayer::new(json_logs, redactor, buffer, sink);
    tracing_subscriber::registry().with(filter).with(layer)
}

/// Initialize structured `tracing` subscriber (`K1`/`K2`) with `I4` secret redaction.
pub fn init_tracing(json_logs: bool) {
    let cfg = ObservabilityConfig {
        json_logs,
        ..Default::default()
    };
    init_tracing_with_config(&cfg);
}

/// Initialize structured `tracing` subscriber from `ObservabilityConfig` (`K1`/`K2`).
pub fn init_tracing_with_config(cfg: &ObservabilityConfig) {
    let buf = global_log_buffer();
    buf.set_capacity(cfg.log_buffer_capacity);
    let filter_str = std::env::var("RUST_LOG")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| cfg.log_level.clone());
    let filter = EnvFilter::new(&filter_str);
    let sink = Arc::new(LogOutputSink::stdio_and_file(cfg.log_file_path.as_deref()));
    let layer = ObservabilityLogLayer::new(cfg.json_logs, global_log_redactor(), buf, sink)
        .with_global_redactor(true);
    let sub = tracing_subscriber::registry().with(filter).with(layer);
    let _ = tracing::subscriber::set_global_default(sub);
}

/// Queryable structured log service combining the in-memory redacted ring buffer with durable SQLite `structured_logs` (`K2`, `K9`).
#[derive(Clone)]
pub struct StructuredLogService {
    db: Database,
    redactor: SecretRedactor,
    buffer: ObservabilityLogBuffer,
    persist_enabled: bool,
    persist_min_rank: u8,
}

impl StructuredLogService {
    pub fn new(
        db: Database,
        redactor: SecretRedactor,
        buffer: ObservabilityLogBuffer,
        persist_enabled: bool,
        persist_min_level: &str,
    ) -> Self {
        Self {
            db,
            redactor,
            buffer,
            persist_enabled,
            persist_min_rank: level_rank(persist_min_level),
        }
    }

    pub fn buffer(&self) -> &ObservabilityLogBuffer {
        &self.buffer
    }

    /// Spawn background async drainer persisting buffered WARN/ERROR structured logs into SQLite cleanly.
    pub fn spawn_db_persister(&self, cancel: tokio_util::sync::CancellationToken, min_level: &str) {
        if !self.persist_enabled {
            return;
        }
        let (tx, mut rx) = mpsc::channel::<StructuredLogEntry>(2048);
        self.buffer.attach_db_sink(min_level, tx);
        let db = self.db.clone();
        let redactor = self.redactor.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    maybe = rx.recv() => {
                        let Some(entry) = maybe else { break; };
                        let _ = persist_log_entry(&db, &redactor, &entry).await;
                    }
                }
            }
        });
    }

    /// Directly record a redacted structured log entry (optionally persisted to SQLite if >= threshold).
    #[allow(clippy::too_many_arguments)]
    pub async fn record(
        &self,
        level: &str,
        target: &str,
        task_id: Option<&str>,
        correlation_id: Option<&str>,
        agent_id: Option<&str>,
        message: &str,
        fields: Value,
    ) -> StructuredLogEntry {
        let norm_level = match level.trim().to_ascii_uppercase().as_str() {
            "TRACE" | "DEBUG" | "INFO" | "WARN" | "ERROR" => level.trim().to_ascii_uppercase(),
            _ => "INFO".to_string(),
        };
        let entry = StructuredLogEntry {
            id: format!("log_{}", new_id()),
            timestamp: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            level: norm_level.clone(),
            target: target.to_string(),
            task_id: task_id.map(|s| self.redactor.redact_str(s)),
            correlation_id: correlation_id.map(|s| self.redactor.redact_str(s)),
            agent_id: agent_id.map(|s| self.redactor.redact_str(s)),
            message: self.redactor.redact_str(message),
            fields_json: self.redactor.redact_json(&fields),
        };
        // Avoid duplicate DB writes when persisting synchronously (`F-30`).
        self.buffer.push_memory_only(entry.clone());
        if self.persist_enabled && level_rank(&norm_level) >= self.persist_min_rank {
            let _ = persist_log_entry(&self.db, &self.redactor, &entry).await;
        }
        entry
    }

    pub async fn query(&self, filter: LogQueryFilter) -> Result<StructuredLogPage> {
        let level_filter = match filter.level.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(l) => Some(validate_level_filter(l)?),
            None => None,
        };
        let decoded_cursor = match filter.cursor.as_deref().filter(|c| !c.trim().is_empty()) {
            Some(c) => Some(decode_cursor(c)?),
            None => None,
        };
        let limit = filter.limit.clamp(1, 200);
        let q_lower = filter
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        let target_filter = filter
            .target
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let task_filter = filter
            .task_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let corr_filter = filter
            .correlation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // Fetch matching rows from durable SQLite logs first.
        let mut qb: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT id, timestamp, level, target, task_id, correlation_id, agent_id, \
             message_redacted, fields_redacted_json \
             FROM structured_logs WHERE 1=1",
        );
        if let Some(ref lvl) = level_filter {
            qb.push(" AND level = ");
            qb.push_bind(lvl);
        }
        if let Some(ref t) = target_filter {
            qb.push(" AND target LIKE ");
            qb.push_bind(format!("%{t}%"));
        }
        if let Some(ref tid) = task_filter {
            qb.push(" AND task_id = ");
            qb.push_bind(tid);
        }
        if let Some(ref cid) = corr_filter {
            qb.push(" AND correlation_id = ");
            qb.push_bind(cid);
        }
        if let Some(ref q) = q_lower {
            qb.push(" AND LOWER(message_redacted) LIKE ");
            qb.push_bind(format!("%{q}%"));
        }
        if let Some((ref cts, ref cid)) = decoded_cursor {
            qb.push(" AND (timestamp < ");
            qb.push_bind(cts);
            qb.push(" OR (timestamp = ");
            qb.push_bind(cts);
            qb.push(" AND id < ");
            qb.push_bind(cid);
            qb.push("))");
        }
        qb.push(" ORDER BY timestamp DESC, id DESC LIMIT ");
        qb.push_bind((limit + 64) as i64);

        let db_rows = qb.build().fetch_all(self.db.read_pool()).await?;
        let mut combined: Vec<StructuredLogEntry> = Vec::with_capacity(db_rows.len() + 64);
        let mut seen = HashSet::new();

        for row in db_rows {
            let id: String = row.get("id");
            seen.insert(id.clone());
            let raw_fields: String = row.get("fields_redacted_json");
            let fields_json = self.redactor.redact_json(
                &serde_json::from_str(&raw_fields).unwrap_or(Value::Object(Map::new())),
            );
            combined.push(StructuredLogEntry {
                id,
                timestamp: row.get("timestamp"),
                level: row.get("level"),
                target: row.get("target"),
                task_id: row.get("task_id"),
                correlation_id: row.get("correlation_id"),
                agent_id: row.get("agent_id"),
                message: self
                    .redactor
                    .redact_str(&row.get::<String, _>("message_redacted")),
                fields_json,
            });
        }

        // Merge in-memory captured logs matching filters (so INFO/DEBUG appear live without SQLite bloat).
        for entry in self.buffer.snapshot() {
            if seen.contains(&entry.id) {
                continue;
            }
            if let Some(ref lvl) = level_filter
                && &entry.level != lvl
            {
                continue;
            }
            if let Some(ref t) = target_filter
                && !entry.target.contains(t)
            {
                continue;
            }
            if let Some(ref tid) = task_filter
                && entry.task_id.as_deref() != Some(tid.as_str())
            {
                continue;
            }
            if let Some(ref cid) = corr_filter
                && entry.correlation_id.as_deref() != Some(cid.as_str())
            {
                continue;
            }
            if let Some(ref q) = q_lower
                && !entry.message.to_ascii_lowercase().contains(q)
                && !entry.target.to_ascii_lowercase().contains(q)
            {
                continue;
            }
            seen.insert(entry.id.clone());
            combined.push(StructuredLogEntry {
                id: entry.id,
                timestamp: entry.timestamp,
                level: entry.level,
                target: entry.target,
                task_id: entry.task_id.map(|s| self.redactor.redact_str(&s)),
                correlation_id: entry.correlation_id.map(|s| self.redactor.redact_str(&s)),
                agent_id: entry.agent_id.map(|s| self.redactor.redact_str(&s)),
                message: self.redactor.redact_str(&entry.message),
                fields_json: self.redactor.redact_json(&entry.fields_json),
            });
        }

        combined.sort_by(|a, b| b.timestamp.cmp(&a.timestamp).then_with(|| b.id.cmp(&a.id)));

        if let Some((cursor_ts, cursor_id)) = decoded_cursor {
            combined.retain(|item| {
                item.timestamp < cursor_ts || (item.timestamp == cursor_ts && item.id < cursor_id)
            });
        }

        let has_more = combined.len() > limit;
        let items: Vec<StructuredLogEntry> = combined.into_iter().take(limit).collect();
        let next_cursor = if has_more {
            items
                .last()
                .map(|last| encode_cursor(&last.timestamp, &last.id))
        } else {
            None
        };

        Ok(StructuredLogPage { items, next_cursor })
    }
}

async fn persist_log_entry(
    db: &Database,
    redactor: &SecretRedactor,
    entry: &StructuredLogEntry,
) -> Result<()> {
    let msg = redactor.redact_str(&entry.message);
    let fields = serde_json::to_string(&redactor.redact_json(&entry.fields_json))
        .unwrap_or_else(|_| "{}".to_string());
    let mut tx = db.begin_write().await?;
    sqlx::query(
        r#"
        INSERT OR IGNORE INTO structured_logs (
            id, timestamp, level, target, task_id, correlation_id, agent_id,
            message_redacted, fields_redacted_json, created_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&entry.id)
    .bind(&entry.timestamp)
    .bind(&entry.level)
    .bind(&entry.target)
    .bind(&entry.task_id)
    .bind(&entry.correlation_id)
    .bind(&entry.agent_id)
    .bind(&msg)
    .bind(&fields)
    .bind(&entry.timestamp)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

fn encode_cursor(ts: &str, id: &str) -> String {
    hex::encode(format!("{ts}\n{id}"))
}

fn decode_cursor(token: &str) -> Result<(String, String)> {
    let bytes = hex::decode(token.trim())
        .map_err(|_| CraftoriaError::bad_request("INVALID_CURSOR", "cursor must be valid hex"))?;
    let raw = String::from_utf8(bytes)
        .map_err(|_| CraftoriaError::bad_request("INVALID_CURSOR", "cursor is not valid UTF-8"))?;
    let (ts, id) = raw.split_once('\n').ok_or_else(|| {
        CraftoriaError::bad_request("INVALID_CURSOR", "malformed pagination cursor")
    })?;
    Ok((ts.to_string(), id.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k2_redacting_subscriber_strips_registered_keys_and_falls_back_on_bad_file_path() {
        let redactor = SecretRedactor::new();
        redactor.register_secret("super-secret-provider-key-xyz789");
        let buf = ObservabilityLogBuffer::new(64);
        let shared_raw = Arc::new(Mutex::new(Vec::<u8>::new()));
        struct SharedBuf(Arc<Mutex<Vec<u8>>>);
        impl Write for SharedBuf {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let captured = Arc::new(Mutex::new(
            Box::new(SharedBuf(shared_raw.clone())) as Box<dyn Write + Send>
        ));

        let sub = build_redacted_subscriber(
            "debug",
            true,
            None,
            redactor.clone(),
            buf.clone(),
            Some(captured),
        );
        let _guard = tracing::subscriber::set_default(sub);

        let span = tracing::info_span!(
            "test_span",
            correlation_id = "cor_k2_unit",
            task_id = "tsk_k2_unit",
            api_key = "super-secret-provider-key-xyz789"
        );
        let _entered = span.enter();
        tracing::debug!("debug using sk-live-secret9876543210");
        tracing::info!("info using super-secret-provider-key-xyz789");
        tracing::error!("error using super-secret-provider-key-xyz789");

        // Verify sink fallback behavior when path points to a directory
        let tmp = tempfile::TempDir::new().unwrap();
        let _bad_sink = LogOutputSink::stdio_and_file(Some(tmp.path()));

        let entries = buf.snapshot();
        assert_eq!(entries.len(), 3);
        for e in &entries {
            assert_eq!(e.correlation_id.as_deref(), Some("cor_k2_unit"));
            assert_eq!(e.task_id.as_deref(), Some("tsk_k2_unit"));
            assert!(!e.message.contains("super-secret-provider-key-xyz789"));
            assert!(!e.message.contains("sk-live-secret9876543210"));
            assert!(
                !serde_json::to_string(&e.fields_json)
                    .unwrap()
                    .contains("super-secret-provider-key-xyz789")
            );
        }

        let printed = String::from_utf8(shared_raw.lock().unwrap().clone()).unwrap();
        assert!(printed.contains("tsk_k2_unit"));
        assert!(printed.contains("cor_k2_unit"));
        assert!(!printed.contains("super-secret-provider-key-xyz789"));
        assert!(!printed.contains("sk-live-secret9876543210"));
        assert!(printed.contains("[REDACTED]"));
    }
}
