use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, Notify, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::security::path_guard::canonicalize_in_workspace;
use crate::security::redaction::SecretRedactor;
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput};

#[cfg(unix)]
unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

#[cfg(unix)]
const SIGTERM: i32 = 15;
#[cfg(unix)]
const SIGKILL: i32 = 9;

/// Allowed non-secret environment variables that callers may explicitly pass through (`I4`/`I5`).
const SAFE_PASSTHROUGH_EXACT: &[&str] = &[
    "RUST_LOG",
    "RUST_BACKTRACE",
    "NO_COLOR",
    "CLICOLOR",
    "CI",
    "CARGO_TERM_COLOR",
    "PYTHONUNBUFFERED",
    "NODE_ENV",
    "TZ",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessStatus {
    Running,
    Exited,
    Killed,
    TimedOut,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessSnapshot {
    pub id: String,
    pub pid: Option<u32>,
    pub task_id: String,
    pub agent_id: String,
    pub workspace_id: Option<String>,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub status: ProcessStatus,
    pub exit_code: Option<i32>,
    pub started_at: String,
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessOutputSnapshot {
    pub process: ProcessSnapshot,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

#[derive(Debug, Clone)]
pub struct ForegroundRunResult {
    pub process_id: String,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone)]
pub struct SpawnOptions {
    pub task_id: String,
    pub agent_id: String,
    pub workspace_id: Option<String>,
    pub cwd: PathBuf,
    pub program: String,
    pub args: Vec<String>,
    pub env_passthrough: Vec<String>,
    /// Optional non-secret extra env vars supplied internally (e.g., MCP `secret_ref` or `CRAFTORIA_TOOL_ARGS`).
    pub extra_env: Vec<(String, String)>,
    pub max_memory_bytes: Option<u64>,
}

struct BoundedOutput {
    bytes: VecDeque<u8>,
    cap: usize,
    truncated: bool,
}

impl BoundedOutput {
    fn new(cap: usize) -> Self {
        Self {
            bytes: VecDeque::new(),
            cap: cap.max(1024),
            truncated: false,
        }
    }

    fn push_slice(&mut self, chunk: &[u8]) {
        if chunk.len() >= self.cap {
            self.bytes.clear();
            self.bytes.extend(&chunk[chunk.len() - self.cap..]);
            self.truncated = true;
            return;
        }
        let overflow = (self.bytes.len() + chunk.len()).saturating_sub(self.cap);
        if overflow > 0 {
            for _ in 0..overflow {
                self.bytes.pop_front();
            }
            self.truncated = true;
        }
        self.bytes.extend(chunk);
    }

    fn to_lossy_string(&self, tail_bytes: usize) -> String {
        let slice: Vec<u8> = self.bytes.iter().copied().collect();
        let start = slice.len().saturating_sub(tail_bytes);
        String::from_utf8_lossy(&slice[start..]).into_owned()
    }
}

struct ProcessEntry {
    id: String,
    pid: Option<u32>,
    pgid: Option<i32>,
    task_id: String,
    agent_id: String,
    workspace_id: Option<String>,
    command: String,
    args: Vec<String>,
    cwd: PathBuf,
    status: ProcessStatus,
    exit_code: Option<i32>,
    started_at: String,
    ended_at: Option<String>,
    stdout: BoundedOutput,
    stderr: BoundedOutput,
    stdin_tx: Option<mpsc::Sender<Vec<u8>>>,
    kill_notify: Arc<Notify>,
    scratch_dir: Option<PathBuf>,
}

impl ProcessEntry {
    fn snapshot(&self) -> ProcessSnapshot {
        ProcessSnapshot {
            id: self.id.clone(),
            pid: self.pid,
            task_id: self.task_id.clone(),
            agent_id: self.agent_id.clone(),
            workspace_id: self.workspace_id.clone(),
            command: self.command.clone(),
            args: self.args.clone(),
            cwd: self.cwd.to_string_lossy().into_owned(),
            status: self.status,
            exit_code: self.exit_code,
            started_at: self.started_at.clone(),
            ended_at: self.ended_at.clone(),
        }
    }
}

struct ProcessRegistry {
    entries: HashMap<String, Arc<Mutex<ProcessEntry>>>,
}

impl Drop for ProcessRegistry {
    fn drop(&mut self) {
        // Best-effort synchronous cleanup of any live process groups if AppState is dropped in tests.
        for entry in self.entries.values() {
            if let Ok(mut guard) = entry.try_lock()
                && guard.status == ProcessStatus::Running
            {
                if let Some(pgid) = guard.pgid {
                    terminate_process_group_sync(pgid, true);
                } else if let Some(pid) = guard.pid {
                    terminate_pid_sync(pid, true);
                }
                guard.status = ProcessStatus::Killed;
                guard.ended_at = Some(now_utc_iso());
                cleanup_scratch(guard.scratch_dir.take());
            }
        }
    }
}

/// Manages `D4` child OS process lifecycles, process-group termination, stripped `I4`/`I5` environments,
/// concurrency bounds, and cancellation/shutdown cleanup.
#[derive(Clone)]
pub struct ProcessManager {
    registry: Arc<std::sync::Mutex<ProcessRegistry>>,
    concurrency_sem: Arc<Semaphore>,
    output_cap_bytes: usize,
    default_max_memory_bytes: Option<u64>,
    default_max_cpu_secs: Option<u64>,
    sandbox_strict: bool,
    redactor: SecretRedactor,
}

impl ProcessManager {
    pub fn new(
        max_concurrent_processes: usize,
        output_cap_bytes: usize,
        default_max_memory_bytes: Option<u64>,
        redactor: SecretRedactor,
    ) -> Self {
        Self {
            registry: Arc::new(std::sync::Mutex::new(ProcessRegistry {
                entries: HashMap::new(),
            })),
            concurrency_sem: Arc::new(Semaphore::new(max_concurrent_processes.max(1))),
            output_cap_bytes: output_cap_bytes.max(4096),
            default_max_memory_bytes,
            default_max_cpu_secs: None,
            sandbox_strict: false,
            redactor,
        }
    }

    pub fn with_sandbox_limits(mut self, max_cpu_secs: Option<u64>, sandbox_strict: bool) -> Self {
        self.default_max_cpu_secs = max_cpu_secs;
        self.sandbox_strict = sandbox_strict;
        self
    }

    pub fn active_count(&self) -> usize {
        let entries: Vec<_> = {
            let guard = self
                .registry
                .lock()
                .expect("process registry lock poisoned");
            guard.entries.values().cloned().collect()
        };
        entries
            .into_iter()
            .filter(|e| {
                e.try_lock()
                    .map(|g| g.status == ProcessStatus::Running)
                    .unwrap_or(true)
            })
            .count()
    }

    /// Spawn a tracked background child process (`D4`) with stripped environment & process group.
    pub async fn spawn_background(&self, opts: SpawnOptions) -> Result<ProcessSnapshot> {
        let permit = self
            .concurrency_sem
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                CraftoriaError::RateLimited(
                    "maximum concurrent child process limit reached".to_string(),
                )
            })?;

        let (entry_arc, mut child, stdin_handle) = self.spawn_internal(&opts).await?;

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let (stdin_tx, mut stdin_rx) = mpsc::channel::<Vec<u8>>(64);
        {
            let mut g = entry_arc.lock().await;
            g.stdin_tx = Some(stdin_tx);
        }

        // Stdin writer task
        if let Some(mut stdin) = stdin_handle {
            tokio::spawn(async move {
                while let Some(bytes) = stdin_rx.recv().await {
                    if stdin.write_all(&bytes).await.is_err() {
                        break;
                    }
                    let _ = stdin.flush().await;
                }
            });
        }

        // Stdout & stderr bounded readers
        let out_entry = entry_arc.clone();
        let out_redactor = self.redactor.clone();
        let out_task = tokio::spawn(async move {
            if let Some(mut reader) = stdout_pipe {
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let text = out_redactor.redact_str(&String::from_utf8_lossy(&buf[..n]));
                    let mut g = out_entry.lock().await;
                    g.stdout.push_slice(text.as_bytes());
                }
            }
        });

        let err_entry = entry_arc.clone();
        let err_redactor = self.redactor.clone();
        let err_task = tokio::spawn(async move {
            if let Some(mut reader) = stderr_pipe {
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let text = err_redactor.redact_str(&String::from_utf8_lossy(&buf[..n]));
                    let mut g = err_entry.lock().await;
                    g.stderr.push_slice(text.as_bytes());
                }
            }
        });

        let snap = entry_arc.lock().await.snapshot();

        // Background lifecycle waiter
        let mgr_for_prune = self.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let kill_notify = entry_arc.lock().await.kill_notify.clone();
            let mut killed_by_signal = false;

            let exit_status = tokio::select! {
                res = child.wait() => res.ok(),
                _ = kill_notify.notified() => {
                    killed_by_signal = true;
                    let (pgid, pid) = {
                        let g = entry_arc.lock().await;
                        (g.pgid, g.pid)
                    };
                    terminate_group_graceful(&mut child, pgid, pid).await;
                    child.wait().await.ok()
                }
            };

            // Bound pipe drain wait so leaked grandchild descriptors never wedge process cleanup (`F-30`).
            let _ = tokio::time::timeout(Duration::from_secs(2), out_task).await;
            let _ = tokio::time::timeout(Duration::from_secs(2), err_task).await;

            let mut g = entry_arc.lock().await;
            g.stdin_tx = None;
            g.exit_code = exit_status.and_then(|s| s.code());
            if g.status == ProcessStatus::Running {
                g.status = if killed_by_signal {
                    ProcessStatus::Killed
                } else {
                    ProcessStatus::Exited
                };
            }
            g.ended_at = Some(now_utc_iso());
            cleanup_scratch(g.scratch_dir.take());
            drop(g);

            // Cap retained finished process snapshots to 64 entries (`F-30`).
            if let Ok(mut reg) = mgr_for_prune.registry.lock()
                && reg.entries.len() > 64
            {
                let mut finished: Vec<(String, String)> = Vec::new();
                for (id, arc) in reg.entries.iter() {
                    if let Ok(ent) = arc.try_lock()
                        && ent.status != ProcessStatus::Running
                    {
                        finished.push((
                            id.clone(),
                            ent.ended_at
                                .clone()
                                .unwrap_or_else(|| ent.started_at.clone()),
                        ));
                    }
                }
                if finished.len() > 64 {
                    finished.sort_by(|a, b| a.1.cmp(&b.1));
                    let remove_count = finished.len() - 64;
                    for (old_id, _) in finished.into_iter().take(remove_count) {
                        reg.entries.remove(&old_id);
                    }
                }
            }
        });

        Ok(snap)
    }

    /// Execute a foreground child process bounded by timeout and task cancellation (`D3`, `D8`, `M4`).
    pub async fn run_foreground(
        &self,
        opts: SpawnOptions,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<ForegroundRunResult> {
        let _permit = self
            .concurrency_sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| CraftoriaError::Internal("process semaphore closed".into()))?;

        let started = Instant::now();
        let (entry_arc, mut child, stdin_handle) = self.spawn_internal(&opts).await?;
        drop(stdin_handle);

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let proc_id = entry_arc.lock().await.id.clone();

        let out_entry = entry_arc.clone();
        let out_redactor = self.redactor.clone();
        let out_task = tokio::spawn(async move {
            if let Some(mut reader) = stdout_pipe {
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let text = out_redactor.redact_str(&String::from_utf8_lossy(&buf[..n]));
                    let mut g = out_entry.lock().await;
                    g.stdout.push_slice(text.as_bytes());
                }
            }
        });

        let err_entry = entry_arc.clone();
        let err_redactor = self.redactor.clone();
        let err_task = tokio::spawn(async move {
            if let Some(mut reader) = stderr_pipe {
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let text = err_redactor.redact_str(&String::from_utf8_lossy(&buf[..n]));
                    let mut g = err_entry.lock().await;
                    g.stderr.push_slice(text.as_bytes());
                }
            }
        });

        let kill_notify = entry_arc.lock().await.kill_notify.clone();
        let mut timed_out = false;
        let mut cancelled = false;

        let exit_status = tokio::select! {
            res = child.wait() => res.ok(),
            _ = tokio::time::sleep(timeout) => {
                timed_out = true;
                let (pgid, pid) = {
                    let g = entry_arc.lock().await;
                    (g.pgid, g.pid)
                };
                terminate_group_graceful(&mut child, pgid, pid).await;
                child.wait().await.ok()
            }
            _ = cancel.cancelled() => {
                cancelled = true;
                let (pgid, pid) = {
                    let g = entry_arc.lock().await;
                    (g.pgid, g.pid)
                };
                terminate_group_graceful(&mut child, pgid, pid).await;
                child.wait().await.ok()
            }
            _ = kill_notify.notified() => {
                cancelled = true;
                let (pgid, pid) = {
                    let g = entry_arc.lock().await;
                    (g.pgid, g.pid)
                };
                terminate_group_graceful(&mut child, pgid, pid).await;
                child.wait().await.ok()
            }
        };

        let _ = tokio::time::timeout(Duration::from_millis(250), out_task).await;
        let _ = tokio::time::timeout(Duration::from_millis(250), err_task).await;

        let mut g = entry_arc.lock().await;
        let signal = extract_unix_signal(&exit_status);
        g.exit_code = exit_status.and_then(|s| s.code());
        g.status = if timed_out {
            ProcessStatus::TimedOut
        } else if cancelled {
            ProcessStatus::Killed
        } else {
            ProcessStatus::Exited
        };
        g.ended_at = Some(now_utc_iso());
        let stdout = g.stdout.to_lossy_string(self.output_cap_bytes);
        let stderr = g.stderr.to_lossy_string(self.output_cap_bytes);
        let exit_code = g.exit_code;
        cleanup_scratch(g.scratch_dir.take());

        Ok(ForegroundRunResult {
            process_id: proc_id,
            exit_code,
            signal,
            stdout,
            stderr,
            timed_out,
            cancelled,
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }

    /// Spawn raw child with stdin/stdout piped (also used by `D7` stdio MCP transport).
    pub async fn spawn_raw_piped(&self, opts: &SpawnOptions) -> Result<(String, Child, PathBuf)> {
        let scratch = create_isolated_scratch_dir(&opts.task_id)?;
        let mut cmd = build_sandboxed_command(
            opts,
            &scratch,
            self.default_max_memory_bytes,
            self.default_max_cpu_secs,
            self.sandbox_strict,
        )?;
        let child = cmd.spawn().map_err(|e| {
            cleanup_scratch(Some(scratch.clone()));
            CraftoriaError::Internal(format!("failed to spawn process '{}': {e}", opts.program))
        })?;
        Ok((format!("proc_{}", new_id()), child, scratch))
    }

    async fn spawn_internal(
        &self,
        opts: &SpawnOptions,
    ) -> Result<(
        Arc<Mutex<ProcessEntry>>,
        Child,
        Option<tokio::process::ChildStdin>,
    )> {
        let id = format!("proc_{}", new_id());
        let scratch = create_isolated_scratch_dir(&opts.task_id)?;
        let mut cmd = build_sandboxed_command(
            opts,
            &scratch,
            self.default_max_memory_bytes,
            self.default_max_cpu_secs,
            self.sandbox_strict,
        )?;
        let mut child = cmd.spawn().map_err(|e| {
            cleanup_scratch(Some(scratch.clone()));
            CraftoriaError::Internal(format!("failed to spawn '{}': {e}", opts.program))
        })?;

        let pid = child.id();
        let pgid = pid.map(|p| p as i32);
        let stdin_handle = child.stdin.take();

        let entry = Arc::new(Mutex::new(ProcessEntry {
            id: id.clone(),
            pid,
            pgid,
            task_id: opts.task_id.clone(),
            agent_id: opts.agent_id.clone(),
            workspace_id: opts.workspace_id.clone(),
            command: opts.program.clone(),
            args: opts.args.clone(),
            cwd: opts.cwd.clone(),
            status: ProcessStatus::Running,
            exit_code: None,
            started_at: now_utc_iso(),
            ended_at: None,
            stdout: BoundedOutput::new(self.output_cap_bytes),
            stderr: BoundedOutput::new(self.output_cap_bytes),
            stdin_tx: None,
            kill_notify: Arc::new(Notify::new()),
            scratch_dir: Some(scratch),
        }));

        {
            let mut reg = self
                .registry
                .lock()
                .expect("process registry lock poisoned");
            // Prune old completed records if map grows beyond 512 entries.
            if reg.entries.len() > 512 {
                reg.entries.retain(|_, v| {
                    v.try_lock()
                        .map(|g| g.status == ProcessStatus::Running)
                        .unwrap_or(true)
                });
            }
            reg.entries.insert(id, entry.clone());
        }

        Ok((entry, child, stdin_handle))
    }

    pub async fn list(
        &self,
        task_id: Option<&str>,
        workspace_id: Option<&str>,
        include_finished: bool,
    ) -> Vec<ProcessSnapshot> {
        let entries: Vec<_> = {
            let reg = self
                .registry
                .lock()
                .expect("process registry lock poisoned");
            reg.entries.values().cloned().collect()
        };
        let mut out = Vec::new();
        for entry in entries {
            let g = entry.lock().await;
            if let Some(tid) = task_id
                && g.task_id != tid
            {
                continue;
            }
            if let Some(wid) = workspace_id
                && g.workspace_id.as_deref() != Some(wid)
            {
                continue;
            }
            if !include_finished && g.status != ProcessStatus::Running {
                continue;
            }
            out.push(g.snapshot());
        }
        out.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        out
    }

    pub async fn get_output(
        &self,
        process_id: &str,
        tail_bytes: usize,
    ) -> Result<ProcessOutputSnapshot> {
        let entry = {
            let reg = self
                .registry
                .lock()
                .expect("process registry lock poisoned");
            reg.entries.get(process_id).cloned()
        }
        .ok_or_else(|| {
            CraftoriaError::not_found(
                "PROCESS_NOT_FOUND",
                format!("process '{process_id}' not found"),
            )
        })?;

        let g = entry.lock().await;
        let tail = tail_bytes.min(self.output_cap_bytes);
        Ok(ProcessOutputSnapshot {
            process: g.snapshot(),
            stdout: self.redactor.redact_str(&g.stdout.to_lossy_string(tail)),
            stderr: self.redactor.redact_str(&g.stderr.to_lossy_string(tail)),
            stdout_truncated: g.stdout.truncated,
            stderr_truncated: g.stderr.truncated,
        })
    }

    pub async fn send_input(&self, process_id: &str, input: &[u8]) -> Result<()> {
        let entry = {
            let reg = self
                .registry
                .lock()
                .expect("process registry lock poisoned");
            reg.entries.get(process_id).cloned()
        }
        .ok_or_else(|| {
            CraftoriaError::not_found(
                "PROCESS_NOT_FOUND",
                format!("process '{process_id}' not found"),
            )
        })?;

        let tx = {
            let g = entry.lock().await;
            if g.status != ProcessStatus::Running {
                return Err(CraftoriaError::conflict(
                    "PROCESS_NOT_RUNNING",
                    format!("process '{process_id}' is not running"),
                ));
            }
            g.stdin_tx.clone()
        }
        .ok_or_else(|| {
            CraftoriaError::conflict(
                "PROCESS_STDIN_CLOSED",
                format!("stdin for process '{process_id}' is closed"),
            )
        })?;

        tx.send(input.to_vec()).await.map_err(|_| {
            CraftoriaError::conflict("PROCESS_STDIN_CLOSED", "process stdin pipe closed")
        })
    }

    pub async fn kill_process(&self, process_id: &str, force: bool) -> Result<ProcessSnapshot> {
        let entry = {
            let reg = self
                .registry
                .lock()
                .expect("process registry lock poisoned");
            reg.entries.get(process_id).cloned()
        }
        .ok_or_else(|| {
            CraftoriaError::not_found(
                "PROCESS_NOT_FOUND",
                format!("process '{process_id}' not found"),
            )
        })?;

        let (notify, pgid, pid) = {
            let g = entry.lock().await;
            (g.kill_notify.clone(), g.pgid, g.pid)
        };

        if let Some(pg) = pgid {
            terminate_process_group_sync(pg, force);
        } else if let Some(p) = pid {
            terminate_pid_sync(p, force);
        }
        notify.notify_waiters();

        // Wait briefly for the reaper task to update status and reap zombie.
        for _ in 0..30 {
            let g = entry.lock().await;
            if g.status != ProcessStatus::Running {
                return Ok(g.snapshot());
            }
            drop(g);
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        if let Some(pg) = pgid {
            terminate_process_group_sync(pg, true);
        }
        let mut g = entry.lock().await;
        if g.status == ProcessStatus::Running {
            g.status = ProcessStatus::Killed;
            g.ended_at = Some(now_utc_iso());
            cleanup_scratch(g.scratch_dir.take());
        }
        Ok(g.snapshot())
    }

    /// Kill all active processes associated with `task_id` (`M4` cancellation, `AC-D4-001`).
    pub async fn kill_for_task(&self, task_id: &str) -> usize {
        let matching = self.list(Some(task_id), None, false).await;
        let mut count = 0;
        for proc_snap in matching {
            if self.kill_process(&proc_snap.id, false).await.is_ok() {
                count += 1;
            }
        }
        count
    }

    /// Kill all running processes across the backend (graceful shutdown hook).
    pub async fn kill_all(&self) -> usize {
        let active = self.list(None, None, false).await;
        let mut count = 0;
        for proc_snap in active {
            if self.kill_process(&proc_snap.id, true).await.is_ok() {
                count += 1;
            }
        }
        count
    }
}

fn build_sandboxed_command(
    opts: &SpawnOptions,
    scratch: &Path,
    max_memory_bytes: Option<u64>,
    max_cpu_secs: Option<u64>,
    sandbox_strict: bool,
) -> Result<Command> {
    let mem_limit = opts.max_memory_bytes.or(max_memory_bytes);
    if sandbox_strict && mem_limit.is_none() && max_cpu_secs.is_none() {
        return Err(CraftoriaError::forbidden(
            "SANDBOX_UNAVAILABLE",
            "strict sandbox mode requires configured memory or CPU resource limits",
        ));
    }

    let mut cmd = Command::new(&opts.program);
    cmd.args(&opts.args)
        .current_dir(&opts.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env_clear();

    // Stripped baseline OS environment (`I4` / `I5`): never expose host secrets or Craftoria env vars.
    let safe_path = std::env::var("PATH")
        .unwrap_or_else(|_| "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into());
    cmd.env("PATH", safe_path);
    cmd.env("LANG", "C.UTF-8");
    cmd.env("LC_ALL", "C.UTF-8");
    cmd.env("TERM", "xterm-256color");
    cmd.env("HOME", scratch);
    cmd.env("TMPDIR", scratch);

    #[cfg(windows)]
    {
        cmd.env("USERPROFILE", scratch);
        cmd.env("TEMP", scratch);
        cmd.env("TMP", scratch);
        if let Ok(sysroot) = std::env::var("SystemRoot") {
            cmd.env("SystemRoot", sysroot);
        }
    }

    for var in &opts.env_passthrough {
        if is_safe_passthrough_var(var)
            && let Ok(val) = std::env::var(var)
        {
            cmd.env(var, val);
        }
    }

    for (k, v) in &opts.extra_env {
        cmd.env(k, v);
    }

    #[cfg(unix)]
    {
        // Isolate child into its own process group so timeouts/cancellations kill the entire tree.
        cmd.process_group(0);
        let cpu_limit = max_cpu_secs;
        unsafe {
            cmd.pre_exec(move || {
                // Always suppress core dumps so secret material never spills to core files (`I4`/`I5`).
                let _ = apply_unix_rlimit(RLIMIT_CORE, 0);
                if let Some(limit) = mem_limit
                    && !apply_unix_rlimit(RLIMIT_AS, limit)
                {
                    return Err(std::io::Error::last_os_error());
                }
                if let Some(cpu_secs) = cpu_limit
                    && !apply_unix_rlimit(RLIMIT_CPU, cpu_secs)
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    Ok(cmd)
}

#[cfg(unix)]
const RLIMIT_CPU: i32 = 0;
#[cfg(unix)]
const RLIMIT_CORE: i32 = 4;
#[cfg(all(unix, target_os = "linux"))]
const RLIMIT_AS: i32 = 9;
#[cfg(all(unix, target_os = "macos"))]
const RLIMIT_AS: i32 = 5;

#[cfg(unix)]
unsafe fn apply_unix_rlimit(resource: i32, limit: u64) -> bool {
    #[repr(C)]
    struct RLimit {
        rlim_cur: u64,
        rlim_max: u64,
    }
    unsafe extern "C" {
        fn setrlimit(resource: i32, rlim: *const RLimit) -> i32;
    }
    let lim = RLimit {
        rlim_cur: limit,
        rlim_max: limit,
    };
    unsafe { setrlimit(resource, &lim as *const RLimit) == 0 }
}

fn extract_unix_signal(status: &Option<std::process::ExitStatus>) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.as_ref().and_then(|s| s.signal())
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        None
    }
}

pub fn is_safe_passthrough_var(name: &str) -> bool {
    let upper = name.trim().to_ascii_uppercase();
    if upper.is_empty() || upper.starts_with("CRAFTORIA_") {
        return false;
    }
    const FORBIDDEN_FRAGMENTS: &[&str] = &[
        "KEY",
        "SECRET",
        "TOKEN",
        "PASS",
        "AUTH",
        "CREDENTIAL",
        "PRIVATE",
        "COOKIE",
        "CERT",
        "SIGNING",
    ];
    if FORBIDDEN_FRAGMENTS.iter().any(|frag| upper.contains(frag)) {
        return false;
    }
    SAFE_PASSTHROUGH_EXACT
        .iter()
        .any(|allowed| *allowed == upper)
}

fn create_isolated_scratch_dir(task_id: &str) -> Result<PathBuf> {
    let safe_tid: String = task_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(32)
        .collect();
    let dir = std::env::temp_dir().join(format!("craftoria_proc_{safe_tid}_{}", new_id()));
    std::fs::create_dir_all(&dir).map_err(|e| {
        CraftoriaError::Internal(format!("failed to create process scratch dir: {e}"))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

fn cleanup_scratch(dir: Option<PathBuf>) {
    if let Some(d) = dir {
        let _ = std::fs::remove_dir_all(d);
    }
}

async fn terminate_group_graceful(child: &mut Child, pgid: Option<i32>, pid: Option<u32>) {
    if let Some(pg) = pgid {
        terminate_process_group_sync(pg, false);
    } else if let Some(p) = pid {
        terminate_pid_sync(p, false);
    } else {
        let _ = child.start_kill();
    }

    match tokio::time::timeout(Duration::from_millis(250), child.wait()).await {
        Ok(_) => {}
        Err(_) => {
            if let Some(pg) = pgid {
                terminate_process_group_sync(pg, true);
            } else if let Some(p) = pid {
                terminate_pid_sync(p, true);
            }
            let _ = child.start_kill();
        }
    }
}

fn terminate_process_group_sync(pgid: i32, force: bool) {
    #[cfg(unix)]
    {
        let sig = if force { SIGKILL } else { SIGTERM };
        unsafe {
            let _ = kill(-pgid, sig);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (pgid, force);
    }
}

fn terminate_pid_sync(pid: u32, force: bool) {
    #[cfg(unix)]
    {
        let sig = if force { SIGKILL } else { SIGTERM };
        unsafe {
            let _ = kill(pid as i32, sig);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, force);
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .output();
    }
}

/// Resolve shell command + args cleanly into `(program, args)`.
pub fn resolve_shell_or_direct(command: &str, args: &[String]) -> (String, Vec<String>) {
    if !args.is_empty() {
        return (command.to_string(), args.to_vec());
    }
    #[cfg(unix)]
    {
        (
            "sh".to_string(),
            vec!["-c".to_string(), command.to_string()],
        )
    }
    #[cfg(windows)]
    {
        (
            "cmd".to_string(),
            vec!["/C".to_string(), command.to_string()],
        )
    }
}

fn resolve_workspace_cwd(ctx: &ToolContext, rel_cwd: Option<&str>) -> Result<PathBuf> {
    let root = ctx.workspace_root.as_deref().ok_or_else(|| {
        CraftoriaError::forbidden(
            "NO_WORKSPACE_ASSIGNED",
            "process execution requires an assigned workspace",
        )
    })?;
    let safe_cwd = match rel_cwd {
        Some(rel) if !rel.trim().is_empty() => canonicalize_in_workspace(root, rel, false)?,
        _ => canonicalize_in_workspace(root, "", false)?,
    };
    if !safe_cwd.is_dir() {
        return Err(CraftoriaError::validation(
            "INVALID_CWD",
            "working directory must be an existing directory inside workspace",
        ));
    }
    Ok(safe_cwd)
}

// ============================================================================
// Built-in D4 Tool Handlers
// ============================================================================

pub struct ProcessSpawnTool {
    pub processes: ProcessManager,
}

#[derive(Deserialize)]
struct ProcessSpawnArgs {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    cwd: Option<String>,
    #[serde(default)]
    env_passthrough: Vec<String>,
}

#[async_trait]
impl ToolHandler for ProcessSpawnTool {
    fn name(&self) -> &str {
        "process_spawn"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: ProcessSpawnArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let cwd = resolve_workspace_cwd(ctx, parsed.cwd.as_deref())?;
        let (program, prog_args) = resolve_shell_or_direct(&parsed.command, &parsed.args);
        let snap = self
            .processes
            .spawn_background(SpawnOptions {
                task_id: ctx.task_id.clone(),
                agent_id: ctx.agent_id.clone(),
                workspace_id: ctx.workspace_id.clone(),
                cwd,
                program,
                args: prog_args,
                env_passthrough: parsed.env_passthrough,
                extra_env: Vec::new(),
                max_memory_bytes: None,
            })
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::to_string(&snap).unwrap_or_default(),
        ))
    }
}

pub struct ProcessListTool {
    pub processes: ProcessManager,
}

#[derive(Deserialize)]
struct ProcessListArgs {
    #[serde(default)]
    include_finished: bool,
}

#[async_trait]
impl ToolHandler for ProcessListTool {
    fn name(&self) -> &str {
        "process_list"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: ProcessListArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let items = self
            .processes
            .list(
                Some(&ctx.task_id),
                ctx.workspace_id.as_deref(),
                parsed.include_finished,
            )
            .await;
        Ok(ToolHandlerOutput::text(
            serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".into()),
        ))
    }
}

pub struct ProcessOutputTool {
    pub processes: ProcessManager,
}

#[derive(Deserialize)]
struct ProcessOutputArgs {
    process_id: String,
    #[serde(default = "default_tail_bytes")]
    tail_bytes: usize,
}

fn default_tail_bytes() -> usize {
    64 * 1024
}

#[async_trait]
impl ToolHandler for ProcessOutputTool {
    fn name(&self) -> &str {
        "process_output"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: ProcessOutputArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let out = self
            .processes
            .get_output(&parsed.process_id, parsed.tail_bytes)
            .await?;
        if out.process.task_id != ctx.task_id {
            return Err(CraftoriaError::forbidden(
                "PROCESS_SCOPE_VIOLATION",
                "cannot inspect process belonging to another task",
            ));
        }
        Ok(ToolHandlerOutput::text(
            serde_json::to_string(&out).unwrap_or_default(),
        ))
    }
}

pub struct ProcessInputTool {
    pub processes: ProcessManager,
}

#[derive(Deserialize)]
struct ProcessInputArgs {
    process_id: String,
    input: String,
    #[serde(default = "default_append_nl")]
    append_newline: bool,
}

fn default_append_nl() -> bool {
    true
}

#[async_trait]
impl ToolHandler for ProcessInputTool {
    fn name(&self) -> &str {
        "process_input"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: ProcessInputArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let out = self.processes.get_output(&parsed.process_id, 1024).await?;
        if out.process.task_id != ctx.task_id {
            return Err(CraftoriaError::forbidden(
                "PROCESS_SCOPE_VIOLATION",
                "cannot write to process belonging to another task",
            ));
        }
        let mut payload = parsed.input;
        if parsed.append_newline && !payload.ends_with('\n') {
            payload.push('\n');
        }
        self.processes
            .send_input(&parsed.process_id, payload.as_bytes())
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::json!({ "status": "input_sent", "process_id": parsed.process_id })
                .to_string(),
        ))
    }
}

pub struct ProcessKillTool {
    pub processes: ProcessManager,
}

#[derive(Deserialize)]
struct ProcessKillArgs {
    process_id: String,
    #[serde(default)]
    force: bool,
}

#[async_trait]
impl ToolHandler for ProcessKillTool {
    fn name(&self) -> &str {
        "process_kill"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: ProcessKillArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let out = self.processes.get_output(&parsed.process_id, 1024).await?;
        if out.process.task_id != ctx.task_id {
            return Err(CraftoriaError::forbidden(
                "PROCESS_SCOPE_VIOLATION",
                "cannot kill process belonging to another task",
            ));
        }
        let snap = self
            .processes
            .kill_process(&parsed.process_id, parsed.force)
            .await?;
        Ok(ToolHandlerOutput::text(
            serde_json::to_string(&snap).unwrap_or_default(),
        ))
    }
}
