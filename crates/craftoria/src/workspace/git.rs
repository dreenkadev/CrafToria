use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use tokio_util::sync::CancellationToken;

use crate::core::error::{CraftoriaError, Result};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::path_guard::canonicalize_in_workspace;
use crate::security::redaction::SecretRedactor;
use crate::storage::Database;
use crate::tools::process::{ProcessManager, SpawnOptions};
use crate::workspace::models::{
    GitBranchInfo, GitFileStatusEntry, GitLogEntry, GitPushInput, GitStatusReport,
    resolve_canonical_workspace_root,
};

/// Workspace-scoped Git operations (`G4`) built on `ProcessManager` (`env_clear()`, timeouts,
/// redaction) and `canonicalize_in_workspace` (`I6`).
#[derive(Clone)]
pub struct GitService {
    db: Database,
    processes: ProcessManager,
    redactor: SecretRedactor,
    audit: AuditLogger,
    git_timeout: Duration,
}

impl GitService {
    pub fn new(
        db: Database,
        processes: ProcessManager,
        redactor: SecretRedactor,
        audit: AuditLogger,
        git_timeout: Duration,
    ) -> Self {
        Self {
            db,
            processes,
            redactor,
            audit,
            git_timeout,
        }
    }

    pub async fn status(
        &self,
        workspace_id: &str,
        task_id: &str,
        agent_id: &str,
    ) -> Result<GitStatusReport> {
        let root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;
        if !self
            .is_git_repo(workspace_id, &root, task_id, agent_id)
            .await?
        {
            return Ok(GitStatusReport {
                is_git_repo: false,
                message: Some("not a git repository".to_string()),
                branch: None,
                ahead: 0,
                behind: 0,
                is_clean: true,
                has_conflicts: false,
                staged: Vec::new(),
                unstaged: Vec::new(),
                untracked: Vec::new(),
                conflicts: Vec::new(),
            });
        }

        let res = self
            .run_git(
                workspace_id,
                &root,
                task_id,
                agent_id,
                &["status", "--porcelain=v1", "-b", "--untracked-files=all"],
            )
            .await?;
        if res.exit_code != Some(0) {
            return Err(CraftoriaError::Internal(format!(
                "git status failed: {}",
                self.scrub_git_text(&res.stderr)
            )));
        }

        Ok(parse_git_status_porcelain(&res.stdout))
    }

    pub async fn diff(
        &self,
        workspace_id: &str,
        task_id: &str,
        agent_id: &str,
        staged: bool,
        paths: &[String],
    ) -> Result<String> {
        let root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;
        self.require_git_repo(workspace_id, &root, task_id, agent_id)
            .await?;

        let validated_paths = validate_repo_paths(&root, paths, true)?;
        let mut args: Vec<String> = vec!["diff".to_string()];
        if staged {
            args.push("--cached".to_string());
        }
        if !validated_paths.is_empty() {
            args.push("--".to_string());
            args.extend(validated_paths);
        }

        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let res = self
            .run_git(workspace_id, &root, task_id, agent_id, &arg_refs)
            .await?;
        if res.exit_code != Some(0) {
            return Err(CraftoriaError::Internal(format!(
                "git diff failed: {}",
                self.scrub_git_text(&res.stderr)
            )));
        }
        Ok(self.scrub_git_text(&res.stdout))
    }

    pub async fn log(
        &self,
        workspace_id: &str,
        task_id: &str,
        agent_id: &str,
        limit: usize,
        branch: Option<&str>,
        path: Option<&str>,
    ) -> Result<Vec<GitLogEntry>> {
        let root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;
        self.require_git_repo(workspace_id, &root, task_id, agent_id)
            .await?;

        let cap = limit.clamp(1, 200);
        let mut args = vec![
            "log".to_string(),
            format!("-n{cap}"),
            "--format=%H%x1f%h%x1f%an%x1f%ae%x1f%aI%x1f%s".to_string(),
        ];
        if let Some(br) = branch {
            validate_git_ref_name(br)?;
            args.push(br.to_string());
        }
        if let Some(p) = path {
            let validated = validate_repo_paths(&root, &[p.to_string()], true)?;
            args.push("--".to_string());
            args.extend(validated);
        }

        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let res = self
            .run_git(workspace_id, &root, task_id, agent_id, &arg_refs)
            .await?;
        if res.exit_code != Some(0) {
            // Unborn repository with zero commits returns fatal: your current branch ... does not have any commits yet
            let lower = res.stderr.to_ascii_lowercase();
            if lower.contains("does not have any commits yet")
                || lower.contains("bad default revision 'head'")
            {
                return Ok(Vec::new());
            }
            return Err(CraftoriaError::validation(
                "GIT_LOG_FAILED",
                self.scrub_git_text(&res.stderr),
            ));
        }

        let mut entries = Vec::new();
        for line in res.stdout.lines() {
            let parts: Vec<&str> = line.split('\x1f').collect();
            if parts.len() >= 6 {
                entries.push(GitLogEntry {
                    hash: parts[0].to_string(),
                    short_hash: parts[1].to_string(),
                    author_name: parts[2].to_string(),
                    author_email: parts[3].to_string(),
                    date: parts[4].to_string(),
                    subject: self.scrub_git_text(parts[5]),
                });
            }
        }
        Ok(entries)
    }

    pub async fn list_branches(
        &self,
        workspace_id: &str,
        task_id: &str,
        agent_id: &str,
    ) -> Result<Vec<GitBranchInfo>> {
        let root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;
        self.require_git_repo(workspace_id, &root, task_id, agent_id)
            .await?;

        let res = self
            .run_git(
                workspace_id,
                &root,
                task_id,
                agent_id,
                &[
                    "branch",
                    "--format=%(HEAD)%09%(refname:short)%09%(objectname:short)%09%(upstream:short)",
                ],
            )
            .await?;
        if res.exit_code != Some(0) {
            return Err(CraftoriaError::Internal(format!(
                "git branch failed: {}",
                self.scrub_git_text(&res.stderr)
            )));
        }

        let mut branches = Vec::new();
        for line in res.stdout.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 3 {
                let upstream = parts
                    .get(3)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                branches.push(GitBranchInfo {
                    name: parts[1].trim().to_string(),
                    is_current: parts[0].trim() == "*",
                    commit_short: parts[2].trim().to_string(),
                    upstream,
                });
            }
        }
        Ok(branches)
    }

    pub async fn create_branch(
        &self,
        workspace_id: &str,
        task_id: &str,
        agent_id: &str,
        name: &str,
        start_point: Option<&str>,
        checkout: bool,
    ) -> Result<String> {
        let root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;
        self.require_git_repo(workspace_id, &root, task_id, agent_id)
            .await?;
        validate_git_ref_name(name)?;
        if let Some(sp) = start_point {
            validate_git_ref_name(sp)?;
        }

        let mut args = if checkout {
            vec!["checkout", "-b", name]
        } else {
            vec!["branch", name]
        };
        if let Some(sp) = start_point {
            args.push(sp);
        }

        let res = self
            .run_git(workspace_id, &root, task_id, agent_id, &args)
            .await?;
        if res.exit_code != Some(0) {
            return Err(CraftoriaError::validation(
                "GIT_BRANCH_FAILED",
                self.scrub_git_text(&res.stderr),
            ));
        }
        Ok(name.to_string())
    }

    pub async fn checkout_branch(
        &self,
        workspace_id: &str,
        task_id: &str,
        agent_id: &str,
        name: &str,
    ) -> Result<String> {
        let root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;
        self.require_git_repo(workspace_id, &root, task_id, agent_id)
            .await?;
        validate_git_ref_name(name)?;

        let status = self.status(workspace_id, task_id, agent_id).await?;
        if status.has_conflicts {
            return Err(CraftoriaError::conflict(
                "GIT_MERGE_CONFLICT",
                format!(
                    "cannot checkout branch while unresolved merge conflicts exist: {}",
                    status.conflicts.join(", ")
                ),
            ));
        }

        let res = self
            .run_git(workspace_id, &root, task_id, agent_id, &["checkout", name])
            .await?;
        if res.exit_code != Some(0) {
            return Err(CraftoriaError::validation(
                "GIT_CHECKOUT_FAILED",
                self.scrub_git_text(&res.stderr),
            ));
        }
        Ok(name.to_string())
    }

    pub async fn delete_branch(
        &self,
        workspace_id: &str,
        task_id: &str,
        agent_id: &str,
        name: &str,
        force: bool,
        correlation_id: &str,
    ) -> Result<()> {
        let root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;
        self.require_git_repo(workspace_id, &root, task_id, agent_id)
            .await?;
        validate_git_ref_name(name)?;

        let flag = if force { "-D" } else { "-d" };
        let res = self
            .run_git(
                workspace_id,
                &root,
                task_id,
                agent_id,
                &["branch", flag, name],
            )
            .await?;
        if res.exit_code != Some(0) {
            return Err(CraftoriaError::validation(
                "GIT_BRANCH_DELETE_FAILED",
                self.scrub_git_text(&res.stderr),
            ));
        }

        let _ = self
            .audit
            .record(AuditEntry {
                actor_type: "agent".to_string(),
                actor_id: Some(agent_id.to_string()),
                action: "git.branch_delete".to_string(),
                target_resource: format!("workspace:{workspace_id}:branch:{name}"),
                outcome: "allow".to_string(),
                metadata: serde_json::json!({ "force": force, "task_id": task_id }),
                correlation_id: Some(correlation_id.to_string()),
            })
            .await;

        Ok(())
    }

    pub async fn stage(
        &self,
        workspace_id: &str,
        task_id: &str,
        agent_id: &str,
        paths: &[String],
        all: bool,
    ) -> Result<Vec<String>> {
        let root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;
        self.require_git_repo(workspace_id, &root, task_id, agent_id)
            .await?;

        if !all && paths.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_GIT_STAGE_ARGS",
                "specify non-empty paths or all=true",
            ));
        }

        let mut args = vec!["add".to_string()];
        let staged_targets = if all {
            args.push("-A".to_string());
            args.push("--".to_string());
            args.push(".".to_string());
            vec![".".to_string()]
        } else {
            let validated = validate_repo_paths(&root, paths, true)?;
            args.push("--".to_string());
            args.extend(validated.clone());
            validated
        };

        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let res = self
            .run_git(workspace_id, &root, task_id, agent_id, &arg_refs)
            .await?;
        if res.exit_code != Some(0) {
            return Err(CraftoriaError::validation(
                "GIT_STAGE_FAILED",
                self.scrub_git_text(&res.stderr),
            ));
        }
        Ok(staged_targets)
    }

    pub async fn commit(
        &self,
        workspace_id: &str,
        task_id: &str,
        agent_id: &str,
        message: &str,
        author_name: Option<&str>,
        author_email: Option<&str>,
    ) -> Result<String> {
        let msg = message.trim();
        if msg.is_empty() {
            return Err(CraftoriaError::validation(
                "EMPTY_COMMIT_MESSAGE",
                "commit message cannot be empty",
            ));
        }

        let root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;
        self.require_git_repo(workspace_id, &root, task_id, agent_id)
            .await?;

        let status = self.status(workspace_id, task_id, agent_id).await?;
        if status.has_conflicts {
            return Err(CraftoriaError::conflict(
                "GIT_MERGE_CONFLICT",
                format!(
                    "cannot commit with unresolved merge conflicts in: {}",
                    status.conflicts.join(", ")
                ),
            ));
        }
        if status.staged.is_empty() {
            return Err(CraftoriaError::validation(
                "NOTHING_STAGED",
                "no staged changes to commit",
            ));
        }

        // Resolve author identity safely (never rely on missing host HOME under env_clear()).
        let has_name = self
            .run_git(
                workspace_id,
                &root,
                task_id,
                agent_id,
                &["config", "user.name"],
            )
            .await
            .map(|r| r.exit_code == Some(0) && !r.stdout.trim().is_empty())
            .unwrap_or(false);
        let has_email = self
            .run_git(
                workspace_id,
                &root,
                task_id,
                agent_id,
                &["config", "user.email"],
            )
            .await
            .map(|r| r.exit_code == Some(0) && !r.stdout.trim().is_empty())
            .unwrap_or(false);

        let mut args: Vec<String> = Vec::new();
        if let Some(name) = author_name {
            if name.chars().any(|c| c.is_control()) {
                return Err(CraftoriaError::validation(
                    "INVALID_GIT_AUTHOR",
                    "author_name contains control characters",
                ));
            }
            args.push("-c".to_string());
            args.push(format!("user.name={name}"));
        } else if !has_name {
            args.push("-c".to_string());
            args.push("user.name=Craftoria Agent".to_string());
        }
        if let Some(email) = author_email {
            if email.chars().any(|c| c.is_control()) {
                return Err(CraftoriaError::validation(
                    "INVALID_GIT_AUTHOR",
                    "author_email contains control characters",
                ));
            }
            args.push("-c".to_string());
            args.push(format!("user.email={email}"));
        } else if !has_email {
            args.push("-c".to_string());
            args.push("user.email=agent@craftoria.local".to_string());
        }

        args.push("commit".to_string());
        args.push("-m".to_string());
        args.push(msg.to_string());

        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let res = self
            .run_git(workspace_id, &root, task_id, agent_id, &arg_refs)
            .await?;
        if res.exit_code != Some(0) {
            return Err(CraftoriaError::validation(
                "GIT_COMMIT_FAILED",
                self.scrub_git_text(&res.stderr),
            ));
        }

        let rev = self
            .run_git(
                workspace_id,
                &root,
                task_id,
                agent_id,
                &["rev-parse", "HEAD"],
            )
            .await?;
        Ok(rev.stdout.trim().to_string())
    }

    pub async fn push(&self, input: GitPushInput<'_>) -> Result<String> {
        let GitPushInput {
            workspace_id,
            task_id,
            agent_id,
            remote,
            branch,
            force,
            set_upstream,
            correlation_id,
        } = input;
        let root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;
        self.require_git_repo(workspace_id, &root, task_id, agent_id)
            .await?;

        let rem = remote.unwrap_or("origin");
        validate_git_ref_name(rem)?;
        if let Some(br) = branch {
            validate_git_ref_name(br)?;
        }

        let mut args = vec!["push".to_string()];
        if set_upstream {
            args.push("-u".to_string());
        }
        if force {
            args.push("--force-with-lease".to_string());
        }
        args.push(rem.to_string());
        if let Some(br) = branch {
            args.push(br.to_string());
        }

        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let res = self
            .run_git(workspace_id, &root, task_id, agent_id, &arg_refs)
            .await?;

        let combined = self.scrub_git_text(&format!("{}\n{}", res.stdout, res.stderr));
        let _ = self
            .audit
            .record(AuditEntry {
                actor_type: "agent".to_string(),
                actor_id: Some(agent_id.to_string()),
                action: "git.push".to_string(),
                target_resource: format!("workspace:{workspace_id}:remote:{rem}"),
                outcome: if res.exit_code == Some(0) {
                    "allow".to_string()
                } else {
                    "failed".to_string()
                },
                metadata: serde_json::json!({
                    "task_id": task_id,
                    "force": force,
                    "branch": branch,
                }),
                correlation_id: Some(correlation_id.to_string()),
            })
            .await;

        if res.exit_code != Some(0) {
            return Err(CraftoriaError::validation("GIT_PUSH_FAILED", combined));
        }
        Ok(combined.trim().to_string())
    }

    pub async fn reset(
        &self,
        workspace_id: &str,
        task_id: &str,
        agent_id: &str,
        mode: &str,
        target: Option<&str>,
        correlation_id: &str,
    ) -> Result<String> {
        let root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;
        self.require_git_repo(workspace_id, &root, task_id, agent_id)
            .await?;

        let mode_flag = match mode {
            "soft" => "--soft",
            "mixed" => "--mixed",
            "hard" => "--hard",
            other => {
                return Err(CraftoriaError::validation(
                    "INVALID_GIT_RESET_MODE",
                    format!("unsupported reset mode '{other}'"),
                ));
            }
        };
        let tgt = target.unwrap_or("HEAD");
        validate_git_ref_name(tgt)?;

        let res = self
            .run_git(
                workspace_id,
                &root,
                task_id,
                agent_id,
                &["reset", mode_flag, tgt],
            )
            .await?;

        let _ = self
            .audit
            .record(AuditEntry {
                actor_type: "agent".to_string(),
                actor_id: Some(agent_id.to_string()),
                action: "git.reset".to_string(),
                target_resource: format!("workspace:{workspace_id}"),
                outcome: if res.exit_code == Some(0) {
                    "allow".to_string()
                } else {
                    "failed".to_string()
                },
                metadata: serde_json::json!({
                    "task_id": task_id,
                    "mode": mode,
                    "target": tgt,
                }),
                correlation_id: Some(correlation_id.to_string()),
            })
            .await;

        if res.exit_code != Some(0) {
            return Err(CraftoriaError::validation(
                "GIT_RESET_FAILED",
                self.scrub_git_text(&res.stderr),
            ));
        }
        Ok(self.scrub_git_text(&res.stdout).trim().to_string())
    }

    async fn is_git_repo(
        &self,
        workspace_id: &str,
        root: &Path,
        task_id: &str,
        agent_id: &str,
    ) -> Result<bool> {
        let res = self
            .run_git(
                workspace_id,
                root,
                task_id,
                agent_id,
                &["rev-parse", "--is-inside-work-tree"],
            )
            .await?;
        Ok(res.exit_code == Some(0) && res.stdout.trim() == "true")
    }

    async fn require_git_repo(
        &self,
        workspace_id: &str,
        root: &Path,
        task_id: &str,
        agent_id: &str,
    ) -> Result<()> {
        if !self
            .is_git_repo(workspace_id, root, task_id, agent_id)
            .await?
        {
            return Err(CraftoriaError::validation(
                "NOT_A_GIT_REPOSITORY",
                "workspace is not a git repository",
            ));
        }
        Ok(())
    }

    async fn run_git(
        &self,
        workspace_id: &str,
        root: &Path,
        task_id: &str,
        agent_id: &str,
        git_args: &[&str],
    ) -> Result<crate::tools::process::ForegroundRunResult> {
        let canonical_root = std::fs::canonicalize(root).map_err(|e| {
            CraftoriaError::validation(
                "INVALID_WORKSPACE_PATH",
                format!("cannot resolve workspace root: {e}"),
            )
        })?;
        let mut args = vec![
            "-c".to_string(),
            "credential.helper=".to_string(),
            "-c".to_string(),
            "core.askPass=".to_string(),
        ];
        args.extend(git_args.iter().map(|s| (*s).to_string()));

        self.processes
            .run_foreground(
                SpawnOptions {
                    task_id: task_id.to_string(),
                    agent_id: agent_id.to_string(),
                    workspace_id: Some(workspace_id.to_string()),
                    cwd: canonical_root,
                    program: "git".to_string(),
                    args,
                    env_passthrough: Vec::new(),
                    extra_env: vec![
                        ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
                        ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
                    ],
                    max_memory_bytes: None,
                },
                self.git_timeout,
                CancellationToken::new(),
            )
            .await
    }

    fn scrub_git_text(&self, text: &str) -> String {
        static CRED_URL_RE: OnceLock<Regex> = OnceLock::new();
        let url_re = CRED_URL_RE.get_or_init(|| {
            Regex::new(r"(?i)(https?|ssh|git)://[^\s/@]+@([^\s/]+)")
                .expect("valid git url credential regex")
        });
        let pass1 = url_re.replace_all(text, "${1}://[REDACTED]@${2}");
        self.redactor.redact_str(&pass1)
    }
}

fn validate_repo_paths(
    canonical_root: &std::path::Path,
    paths: &[String],
    allow_nonexistent_leaf: bool,
) -> Result<Vec<String>> {
    let mut out = Vec::with_capacity(paths.len());
    for raw in paths {
        let safe = canonicalize_in_workspace(canonical_root, raw, allow_nonexistent_leaf)?;
        let rel = safe
            .strip_prefix(canonical_root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .map_err(|_| {
                CraftoriaError::forbidden(
                    "WORKSPACE_BOUNDARY_VIOLATION",
                    format!("git path '{raw}' escaped workspace root"),
                )
            })?;
        out.push(if rel.is_empty() { ".".to_string() } else { rel });
    }
    Ok(out)
}

fn validate_git_ref_name(name: &str) -> Result<()> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.contains("..")
        || trimmed.contains(' ')
        || trimmed.contains('\t')
        || trimmed.contains('\n')
        || trimmed.contains('\r')
        || trimmed.contains('\0')
        || trimmed.contains("://")
        || trimmed.contains('@')
        || trimmed.contains('\\')
    {
        return Err(CraftoriaError::validation(
            "INVALID_GIT_REF",
            format!("invalid or unsafe git ref/remote name: '{name}'"),
        ));
    }
    Ok(())
}

fn parse_git_status_porcelain(stdout: &str) -> GitStatusReport {
    let mut branch: Option<String> = None;
    let mut ahead: u32 = 0;
    let mut behind: u32 = 0;
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut untracked = Vec::new();
    let mut conflicts = Vec::new();

    for line in stdout.lines() {
        if let Some(hdr) = line.strip_prefix("## ") {
            let clean = hdr.split("...").next().unwrap_or(hdr).trim();
            if let Some(rest) = clean.strip_prefix("No commits yet on ") {
                branch = Some(rest.trim().to_string());
            } else {
                branch = Some(clean.split_whitespace().next().unwrap_or(clean).to_string());
            }
            if let Some(bracket_start) = hdr.find('[')
                && let Some(bracket_end) = hdr[bracket_start..].find(']')
            {
                let meta = &hdr[bracket_start + 1..bracket_start + bracket_end];
                for part in meta.split(',') {
                    let p = part.trim();
                    if let Some(n) = p.strip_prefix("ahead ") {
                        ahead = n.trim().parse().unwrap_or(0);
                    } else if let Some(n) = p.strip_prefix("behind ") {
                        behind = n.trim().parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let path = line[3..].trim().to_string();

        if x == '?' && y == '?' {
            untracked.push(path);
            continue;
        }

        let is_conflict = matches!((x, y), ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D'));
        if is_conflict {
            conflicts.push(path.clone());
        }

        if x != ' ' && x != '?' {
            staged.push(GitFileStatusEntry {
                path: path.clone(),
                index_status: x.to_string(),
                worktree_status: y.to_string(),
                conflict: is_conflict,
            });
        }
        if y != ' ' && y != '?' {
            unstaged.push(GitFileStatusEntry {
                path,
                index_status: x.to_string(),
                worktree_status: y.to_string(),
                conflict: is_conflict,
            });
        }
    }

    let is_clean =
        staged.is_empty() && unstaged.is_empty() && untracked.is_empty() && conflicts.is_empty();

    GitStatusReport {
        is_git_repo: true,
        message: None,
        branch,
        ahead,
        behind,
        is_clean,
        has_conflicts: !conflicts.is_empty(),
        staged,
        unstaged,
        untracked,
        conflicts,
    }
}
