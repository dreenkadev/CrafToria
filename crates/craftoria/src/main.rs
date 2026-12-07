use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use tokio::net::TcpListener;
use tracing::info;

use craftoria::agent::runtime::{PlanningMode, SubmitTaskInput};
use craftoria::core::config::{DeploymentMode, is_loopback_host};
use craftoria::core::{AppConfig, new_id};
use craftoria::extensibility::{
    ConflictPolicy, ExportBundleInput, ImportBundleInput, PortableBundle,
};
use craftoria::observability::init_tracing_with_config;
use craftoria::storage::{
    BackupScope, BackupService, DataExportRequest, ExportFormat, RestoreScopeTargets,
};
use craftoria::{AppState, CraftoriaPorts};

#[derive(Parser)]
#[command(name = "craftoria", version, about = "Craftoria AI Agent Platform")]
struct Cli {
    /// Path to TOML configuration file
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    /// Emit JSON-formatted structured logs
    #[arg(long, global = true)]
    json_logs: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the Craftoria HTTP/WebSocket backend server
    Serve {
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Bootstrap owner user and issue an API/device bearer token
    InitAuth {
        #[arg(long, default_value = "owner")]
        username: String,
        #[arg(long)]
        password: String,
        #[arg(long, default_value = "local-cli")]
        device_name: String,
    },
    /// Validate or inspect layered Craftoria configuration (`L5`, `L4`)
    Config {
        #[command(subcommand)]
        action: ConfigCliCommand,
    },
    /// Check backend health and subsystem status (`K8`, `L4`)
    Status {
        #[arg(long)]
        server: Option<String>,
        #[arg(long, env = "CRAFTORIA_TOKEN")]
        token: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect or submit agent tasks (`A1`, `L4`)
    Task {
        #[command(subcommand)]
        action: TaskCliCommand,
    },
    /// Manage Craftoria plugins (`L1`, `L4`)
    Plugin {
        #[command(subcommand)]
        action: craftoria::plugins::PluginCliCommand,
    },
    /// Manage Craftoria skills (`C5`, `L4`)
    Skill {
        #[command(subcommand)]
        action: craftoria::skills::SkillCliCommand,
    },
    /// Manage Craftoria agents and roles (`E4`, `E5`, `L4`)
    Agent {
        #[command(subcommand)]
        action: craftoria::agent::AgentCliCommand,
    },
    /// Export portable secret-free definitions (`L6`, `L4`)
    Export {
        #[arg(long)]
        output: PathBuf,
        #[arg(long = "resource")]
        resources: Vec<String>,
        #[arg(long)]
        server: Option<String>,
        #[arg(long, env = "CRAFTORIA_TOKEN")]
        token: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Import portable definitions safely (`L6`, `L4`)
    Import {
        #[arg(long)]
        input: PathBuf,
        #[arg(long, default_value = "skip")]
        conflict: String,
        #[arg(long)]
        confirm_permissions: bool,
        #[arg(long)]
        server: Option<String>,
        #[arg(long, env = "CRAFTORIA_TOKEN")]
        token: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Create, verify, or restore WAL-safe SQLite + workspace/artifacts/skills backups (`M9`, `L4`)
    Backup {
        #[command(subcommand)]
        action: BackupCliCommand,
    },
    /// Export scoped redacted operational data (`M8`: messages, tasks, events, usage, audit)
    DataExport {
        #[arg(long)]
        output: PathBuf,
        #[arg(long, default_value = "json")]
        format: String,
        #[arg(long, value_delimiter = ',')]
        entities: Vec<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        session_id: Option<String>,
        #[arg(long)]
        agent_id: Option<String>,
        #[arg(long)]
        workspace_id: Option<String>,
        #[arg(long)]
        task_id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Authentication & recovery operations (`I8`)
    Auth {
        #[command(subcommand)]
        action: AuthCliCommand,
    },
    /// Security configuration and invariant checks (`I1`-`I10`)
    Security {
        #[command(subcommand)]
        action: SecurityCliCommand,
    },
}

#[derive(Subcommand)]
enum ConfigCliCommand {
    /// Validate TOML + environment configuration and exit cleanly
    Check {
        #[arg(long)]
        json: bool,
    },
    /// Show non-secret effective configuration snapshot (`I4`)
    Show {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum TaskCliCommand {
    /// List recent tasks
    List {
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        server: Option<String>,
        #[arg(long, env = "CRAFTORIA_TOKEN")]
        token: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show details of a single task
    Show {
        id: String,
        #[arg(long)]
        server: Option<String>,
        #[arg(long, env = "CRAFTORIA_TOKEN")]
        token: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Submit a task to an agent
    Run {
        #[arg(long)]
        agent: String,
        #[arg(long)]
        prompt: String,
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long)]
        server: Option<String>,
        #[arg(long, env = "CRAFTORIA_TOKEN")]
        token: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum BackupCliCommand {
    /// Create a verified WAL-safe SQLite backup archive
    /// Create a verified WAL-safe SQLite + workspace/artifacts/skills backup archive
    Create {
        #[arg(long)]
        output: PathBuf,
        #[arg(long, default_value_t = true)]
        verify: bool,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Verify checksum & integrity of an existing backup archive
    Verify {
        archive: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Restore database from a verified backup archive
    Restore {
        archive: PathBuf,
        #[arg(long)]
        confirm: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum AuthCliCommand {
    /// Reset owner password and revoke all active sessions (`I8`, SECURITY-ARCHITECTURE §10.2)
    ResetPassword {
        #[arg(long, default_value = "owner")]
        username: String,
        #[arg(long)]
        password: String,
    },
}

#[derive(Subcommand)]
enum SecurityCliCommand {
    /// Verify runtime security posture, encrypted vault, and audit immutability
    Check,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let mut config = AppConfig::load(cli.config.as_deref())?;
    if cli.json_logs {
        config.observability.json_logs = true;
    }
    let is_serve = matches!(cli.command, None | Some(Commands::Serve { .. }));
    if !is_serve {
        // Keep one-shot CLI `--json` stdout free of noisy info logs.
        config.observability.log_level = "craftoria=warn,tower_http=warn,sqlx=warn".to_string();
    }
    init_tracing_with_config(&config.observability);

    match cli.command.unwrap_or(Commands::Serve {
        host: None,
        port: None,
    }) {
        Commands::Config { action } => match action {
            ConfigCliCommand::Check { json } => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "valid": true,
                            "deployment_mode": config.server.deployment_mode,
                            "host": config.server.host,
                            "port": config.server.port,
                            "require_auth": config.server.require_auth,
                            "database_path": config.database.path,
                        }))?
                    );
                } else {
                    println!(
                        "Configuration valid ({:?}, {}:{}, require_auth={}).",
                        config.server.deployment_mode,
                        config.server.host,
                        config.server.port,
                        config.server.require_auth
                    );
                }
            }
            ConfigCliCommand::Show { json } => {
                let state =
                    AppState::initialize_cli(config.clone(), CraftoriaPorts::default()).await?;
                let snap = state
                    .config_store
                    .build_public_config_snapshot(&state.config)
                    .await;
                state.shutdown_tools().await;
                state.db.shutdown().await;
                let snap = snap?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&snap)?);
                } else {
                    match toml::to_string_pretty(&snap) {
                        Ok(t) => println!("{t}"),
                        Err(_) => println!("{}", serde_json::to_string_pretty(&snap)?),
                    }
                }
            }
        },
        Commands::Status {
            server,
            token,
            json,
        } => {
            if let Some(srv) = resolve_server_url(server) {
                let health: serde_json::Value = remote_get_json(&srv, "/health", None).await?;
                let details: serde_json::Value =
                    remote_get_json(&srv, "/api/v1/system/status", token.as_deref()).await?;
                let combined = serde_json::json!({ "health": health, "status": details });
                if json {
                    println!("{}", serde_json::to_string_pretty(&combined)?);
                } else {
                    println!("Server:  {srv}");
                    println!("Health:  {}", combined["health"]["status"]);
                    println!(
                        "Details: {}",
                        serde_json::to_string_pretty(&combined["status"])?
                    );
                }
            } else {
                let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
                let health = state
                    .monitor
                    .evaluate_health(
                        &state.db,
                        &state.providers_registry,
                        &state.provider_router,
                        &state.mcp_manager,
                        &state.channels,
                        &state.events,
                        false,
                    )
                    .await;
                let metrics = state
                    .monitor
                    .collect_metrics(
                        &state.db,
                        state.runtime.steering(),
                        &state.process_manager,
                        &state.browser_manager,
                        &state.events,
                    )
                    .await?;
                state.shutdown_tools().await;
                state.db.shutdown().await;
                let payload = serde_json::json!({
                    "overall_status": health.overall_status,
                    "database": health.database,
                    "metrics": metrics,
                });
                if json {
                    println!("{}", serde_json::to_string_pretty(&payload)?);
                } else {
                    println!(
                        "Craftoria Status: {} (db={}, active_tasks={}, uptime={}s)",
                        health.overall_status,
                        health.database,
                        metrics.active_tasks,
                        metrics.uptime_sec
                    );
                }
            }
        }
        Commands::Task { action } => match action {
            TaskCliCommand::List {
                status,
                limit,
                server,
                token,
                json,
            } => {
                if let Some(srv) = resolve_server_url(server) {
                    let mut path = format!("/api/v1/tasks?limit={}", limit.clamp(1, 100));
                    if let Some(st) = status {
                        path.push_str(&format!("&status={st}"));
                    }
                    let res = remote_get_json(&srv, &path, token.as_deref()).await?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&res["data"])?);
                    } else if let Some(arr) = res["data"].as_array() {
                        for t in arr {
                            println!(
                                "{} | {} | {}",
                                t["id"].as_str().unwrap_or(""),
                                t["status"].as_str().unwrap_or(""),
                                t["prompt_redacted"].as_str().unwrap_or("")
                            );
                        }
                    }
                } else {
                    let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
                    let parsed_st = status
                        .as_deref()
                        .map(|s| {
                            craftoria::core::TaskStatus::from_db(s)
                                .ok_or_else(|| format!("invalid task status '{s}'"))
                        })
                        .transpose()?;
                    let tasks = state
                        .runtime
                        .tasks()
                        .list_tasks(parsed_st, None, None, None, limit)
                        .await;
                    state.shutdown_tools().await;
                    state.db.shutdown().await;
                    let tasks = tasks?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&tasks)?);
                    } else {
                        for t in tasks {
                            println!("{} | {} | {}", t.id, t.status.as_str(), t.prompt_redacted);
                        }
                    }
                }
            }
            TaskCliCommand::Show {
                id,
                server,
                token,
                json,
            } => {
                if let Some(srv) = resolve_server_url(server) {
                    let res =
                        remote_get_json(&srv, &format!("/api/v1/tasks/{id}"), token.as_deref())
                            .await?;
                    println!("{}", serde_json::to_string_pretty(&res["data"])?);
                } else {
                    let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
                    let task = state.runtime.tasks().get_task(&id).await;
                    state.shutdown_tools().await;
                    state.db.shutdown().await;
                    let task = task?.ok_or_else(|| format!("task '{id}' not found"))?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&task)?);
                    } else {
                        println!("ID:     {}", task.id);
                        println!("Agent:  {}", task.agent_id);
                        println!("Status: {}", task.status.as_str());
                        println!("Prompt: {}", task.prompt_redacted);
                    }
                }
            }
            TaskCliCommand::Run {
                agent,
                prompt,
                workspace,
                server,
                token,
                json,
            } => {
                if let Some(srv) = resolve_server_url(server) {
                    let body = serde_json::json!({
                        "agent_id": agent,
                        "prompt": prompt,
                        "workspace_id": workspace,
                    });
                    let res =
                        remote_post_json(&srv, "/api/v1/tasks", token.as_deref(), &body).await?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&res["data"])?);
                    } else {
                        println!(
                            "Submitted task {} (status={})",
                            res["data"]["id"].as_str().unwrap_or(""),
                            res["data"]["status"].as_str().unwrap_or("")
                        );
                    }
                } else {
                    let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
                    let submitted = state
                        .runtime
                        .submit_task(SubmitTaskInput {
                            agent_id: agent,
                            session_id: None,
                            workspace_id: workspace,
                            goal_id: None,
                            prompt,
                            file_refs: Vec::new(),
                            attachments: Vec::new(),
                            explicit_model_id: None,
                            planning_mode: PlanningMode::Auto,
                            initial_plan: None,
                            max_iterations: None,
                            correlation_id: format!("cor_cli_{}", new_id()),
                            is_subagent: false,
                        })
                        .await;
                    let mut final_task = submitted?;
                    // Wait for local CLI task execution to reach a settled state before shutting down (`F-07`).
                    let deadline =
                        tokio::time::Instant::now() + std::time::Duration::from_secs(300);
                    while tokio::time::Instant::now() < deadline {
                        if let Ok(Some(cur)) = state.runtime.tasks().get_task(&final_task.id).await
                        {
                            final_task = cur;
                            if matches!(
                                final_task.status,
                                craftoria::core::TaskStatus::Completed
                                    | craftoria::core::TaskStatus::Failed
                                    | craftoria::core::TaskStatus::Cancelled
                                    | craftoria::core::TaskStatus::Paused
                                    | craftoria::core::TaskStatus::WaitingForInput
                                    | craftoria::core::TaskStatus::AwaitingApproval
                            ) {
                                break;
                            }
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                    state.shutdown_tools().await;
                    state.db.shutdown().await;
                    let task = final_task;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&task)?);
                    } else {
                        println!(
                            "Task {} finished (status={})",
                            task.id,
                            task.status.as_str()
                        );
                        if let Some(ref summary) = task.result_summary {
                            println!("{summary}");
                        }
                    }
                }
            }
        },
        Commands::Plugin { action } => {
            let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
            let res = craftoria::plugins::run_plugin_cli(&state.plugins, action).await;
            state.shutdown_tools().await;
            state.db.shutdown().await;
            res?;
        }
        Commands::Export {
            output,
            resources,
            server,
            token,
            json,
        } => {
            let bundle_val: serde_json::Value = if let Some(srv) = resolve_server_url(server) {
                let res = remote_post_json(
                    &srv,
                    "/api/v1/export",
                    token.as_deref(),
                    &serde_json::json!({ "resources": resources }),
                )
                .await?;
                res["data"].clone()
            } else {
                let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
                let corr = format!("cor_cli_{}", new_id());
                let res = state
                    .import_export
                    .export_bundle(ExportBundleInput { resources }, "cli_owner", &corr)
                    .await;
                state.shutdown_tools().await;
                state.db.shutdown().await;
                serde_json::to_value(res?)?
            };
            std::fs::write(&output, serde_json::to_string_pretty(&bundle_val)?)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "exported": true,
                        "output": output,
                        "checksum_sha256": bundle_val["checksum_sha256"],
                    }))?
                );
            } else {
                println!("Exported portable bundle to {}", output.display());
            }
        }
        Commands::Import {
            input,
            conflict,
            confirm_permissions,
            server,
            token,
            json,
        } => {
            let raw = std::fs::read_to_string(&input)?;
            let bundle: PortableBundle = serde_json::from_str(&raw)?;
            let policy = match conflict.to_ascii_lowercase().as_str() {
                "skip" => ConflictPolicy::Skip,
                "rename" => ConflictPolicy::Rename,
                "overwrite" => ConflictPolicy::Overwrite,
                other => return Err(format!("invalid conflict policy '{other}'").into()),
            };
            let report_val: serde_json::Value = if let Some(srv) = resolve_server_url(server) {
                let payload = serde_json::json!({
                    "bundle": bundle,
                    "conflict_policy": policy,
                    "confirm_permissions": confirm_permissions,
                });
                let res =
                    remote_post_json(&srv, "/api/v1/import", token.as_deref(), &payload).await?;
                res["data"].clone()
            } else {
                let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
                let corr = format!("cor_cli_{}", new_id());
                let res = state
                    .import_export
                    .import_bundle(
                        ImportBundleInput {
                            bundle,
                            conflict_policy: policy,
                            confirm_permissions,
                        },
                        "cli_owner",
                        &corr,
                    )
                    .await;
                state.shutdown_tools().await;
                state.db.shutdown().await;
                serde_json::to_value(res?)?
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&report_val)?);
            } else {
                println!(
                    "Import complete: {}",
                    serde_json::to_string_pretty(&report_val)?
                );
            }
        }
        Commands::Backup { action } => match action {
            BackupCliCommand::Create {
                output,
                verify,
                label,
                json,
            } => {
                let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
                let workspaces = state
                    .workspaces_svc
                    .list_workspaces()
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|w| (w.id, PathBuf::from(w.root_path)))
                    .collect();
                let cfg_snap = state
                    .config_store
                    .build_public_config_snapshot(&state.config)
                    .await
                    .ok();
                let scope = BackupScope {
                    label,
                    workspaces,
                    artifacts_dir: Some(state.config.effective_artifacts_dir()),
                    skills_dir: Some(state.config.effective_skills_dir()),
                    config_snapshot: cfg_snap,
                    redactor: Some(state.redactor.clone()),
                };
                let summary =
                    BackupService::create_full_backup(&state.db, &output, verify, &scope).await;
                state.shutdown_tools().await;
                state.db.shutdown().await;
                let summary = summary?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&summary)?);
                } else {
                    println!(
                        "Created backup {} -> {} (status={}, integrity_ok={}, sha256={})",
                        summary.id,
                        summary.archive_path,
                        summary.status,
                        summary.integrity_ok,
                        summary.checksum_sha256
                    );
                }
            }
            BackupCliCommand::Verify { archive, json } => {
                let summary = BackupService::verify_backup(&archive).await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&summary)?);
                } else {
                    println!(
                        "Verified backup {} (schema_version={}, integrity_ok={}, sha256={})",
                        summary.archive_path,
                        summary.manifest.schema_version,
                        summary.integrity_ok,
                        summary.checksum_sha256
                    );
                }
            }
            BackupCliCommand::Restore {
                archive,
                confirm,
                json,
            } => {
                if !confirm {
                    return Err("restore overwrites the database; pass --confirm to proceed".into());
                }
                let targets = RestoreScopeTargets {
                    workspaces: Vec::new(),
                    artifacts_dir: Some(config.effective_artifacts_dir()),
                    skills_dir: Some(config.effective_skills_dir()),
                };
                let summary = BackupService::restore_full_backup(
                    &archive,
                    &config.database.path,
                    &targets,
                    None,
                    None,
                )
                .await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&summary)?);
                } else {
                    println!(
                        "Restored {} -> {}",
                        summary.archive_path,
                        config.database.path.display()
                    );
                }
            }
        },
        Commands::DataExport {
            output,
            format,
            entities,
            from,
            to,
            session_id,
            agent_id,
            workspace_id,
            task_id,
            json,
        } => {
            let fmt = match format.trim().to_ascii_lowercase().as_str() {
                "json" => ExportFormat::Json,
                "csv" => ExportFormat::Csv,
                "markdown" | "md" => ExportFormat::Markdown,
                other => {
                    return Err(
                        format!("unsupported export format '{other}' (json|csv|markdown)").into(),
                    );
                }
            };
            let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
            let corr = format!("cor_cli_export_{}", new_id());
            let req = DataExportRequest {
                entities,
                format: fmt,
                from,
                to,
                session_id,
                agent_id,
                workspace_id,
                task_id,
                limit_per_entity: None,
            };
            let outcome = state
                .data_export
                .export_data(&req, "cli_owner", &corr)
                .await;
            state.shutdown_tools().await;
            state.db.shutdown().await;
            let outcome = outcome?;
            std::fs::write(&output, &outcome.body)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "exported": true,
                        "output": output,
                        "format": outcome.format,
                        "total_rows": outcome.total_rows,
                        "row_counts": outcome.row_counts,
                    }))?
                );
            } else {
                println!(
                    "Exported {} redacted records ({:?}) to {}",
                    outcome.total_rows,
                    outcome.format,
                    output.display()
                );
            }
        }
        Commands::InitAuth {
            username,
            password,
            device_name,
        } => {
            let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
            let user_id = state.auth.ensure_owner_user(&username, &password).await?;
            let (token, device_id, session_id) = state
                .auth
                .issue_device_session(&user_id, &device_name, "cli", 24 * 30)
                .await?;
            println!("User initialized: {user_id}");
            println!("Device ID:        {device_id}");
            println!("Session ID:       {session_id}");
            println!("Bearer Token:     {token}");
            state.shutdown_tools().await;
            state.db.shutdown().await;
        }
        Commands::Skill { action } => {
            let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
            let res = craftoria::skills::run_skill_cli(&state.skills, action).await;
            state.shutdown_tools().await;
            state.db.shutdown().await;
            res?;
        }
        Commands::Agent { action } => {
            let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
            let res = craftoria::agent::run_agent_cli(&state.agents, action).await;
            state.shutdown_tools().await;
            state.db.shutdown().await;
            res?;
        }
        Commands::Auth { action } => match action {
            AuthCliCommand::ResetPassword { username, password } => {
                let state = AppState::initialize_cli(config, CraftoriaPorts::default()).await?;
                let corr = format!("cor_cli_{}", new_id());
                let res = state.auth.reset_password(&username, &password, &corr).await;
                state.shutdown_tools().await;
                state.db.shutdown().await;
                let revoked = res?;
                println!("Password updated for '{username}'. Revoked {revoked} active session(s).");
            }
        },
        Commands::Security { action } => match action {
            SecurityCliCommand::Check => {
                let state =
                    AppState::initialize_cli(config.clone(), CraftoriaPorts::default()).await?;
                let report = run_security_check(&state).await;
                state.shutdown_tools().await;
                state.db.shutdown().await;
                report?;
            }
        },
        Commands::Serve { host, port } => {
            if let Some(h) = host {
                config.server.host = h;
            }
            if let Some(p) = port {
                config.server.port = p;
            }
            // Re-enforce non-loopback auth guard after CLI overrides.
            if config.server.deployment_mode == DeploymentMode::Cloud
                || !is_loopback_host(&config.server.host)
            {
                config.server.require_auth = true;
            }
            config.validate()?;

            let bind_addr: SocketAddr = format!("{}:{}", config.server.host, config.server.port)
                .parse()
                .map_err(|e| format!("invalid bind address: {e}"))?;

            let state = AppState::initialize(config, CraftoriaPorts::default()).await?;
            let router = state.router();

            let listener = TcpListener::bind(bind_addr).await?;
            info!(address = %bind_addr, "Craftoria backend listening");

            let state_shutdown = state.clone();
            axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    shutdown_signal().await;
                    info!(
                        "shutdown signal received; cancelling active tasks and checkpointing WAL"
                    );
                    state_shutdown.runtime.steering().cancel_all().await;
                    state_shutdown.shutdown_tools().await;
                })
                .await?;

            state.automation.shutdown();
            state.db.shutdown().await;
        }
    }

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

async fn run_security_check(state: &AppState) -> Result<(), Box<dyn std::error::Error>> {
    let non_loopback = !is_loopback_host(&state.config.server.host);
    let auth_ok = state.config.server.require_auth
        || !non_loopback && state.config.server.deployment_mode == DeploymentMode::Local;
    let owner_init = state.auth.owner_initialized().await?;
    let trigger_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name IN ('trg_audit_logs_no_update', 'trg_audit_logs_no_delete')",
    )
    .fetch_one(state.db.read_pool())
    .await?;
    let untrusted_mcp: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM mcp_servers WHERE trust_approved = 0")
            .fetch_one(state.db.read_pool())
            .await?;
    let pending_skills: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM skills WHERE approval_status = 'pending'")
            .fetch_one(state.db.read_pool())
            .await?;

    println!("Craftoria Security Check (`I1`-`I10`)");
    println!(
        "  Bind host:                 {} ({:?})",
        state.config.server.host, state.config.server.deployment_mode
    );
    println!(
        "  Authentication required:   {}",
        state.config.server.require_auth
    );
    println!("  Owner account configured:  {owner_init}");
    println!("  Audit immutability trgs:   {trigger_count}/2");
    println!(
        "  Secret vault path:         {}",
        state.config.effective_vault_path().display()
    );
    println!("  Untrusted MCP servers:     {untrusted_mcp}");
    println!("  Pending skills:            {pending_skills}");

    if !auth_ok {
        return Err("non-loopback or cloud deployment must require authentication".into());
    }
    if trigger_count < 2 {
        return Err("missing audit_logs append-only immutability triggers".into());
    }
    Ok(())
}

fn resolve_server_url(explicit: Option<String>) -> Option<String> {
    explicit
        .or_else(|| std::env::var("CRAFTORIA_SERVER_URL").ok())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
}

async fn remote_get_json(
    server: &str,
    path: &str,
    token: Option<&str>,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let url = format!("{server}{path}");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let mut req = client.get(&url);
    if let Some(tok) = token {
        req = req.bearer_auth(tok);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("failed connecting to Craftoria server '{server}': {e}"))?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(format!("server returned HTTP {status} for {path}: {text}").into());
    }
    Ok(serde_json::from_str(&text)?)
}

async fn remote_post_json(
    server: &str,
    path: &str,
    token: Option<&str>,
    body: &serde_json::Value,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let url = format!("{server}{path}");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let mut req = client.post(&url).json(body);
    if let Some(tok) = token {
        req = req.bearer_auth(tok);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("failed connecting to Craftoria server '{server}': {e}"))?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(format!("server returned HTTP {status} for {path}: {text}").into());
    }
    Ok(serde_json::from_str(&text)?)
}
