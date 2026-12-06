use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use tokio::net::TcpListener;
use tracing::info;

use craftoria::core::AppConfig;
use craftoria::observability::init_tracing;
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
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    init_tracing(cli.json_logs);

    let mut config = AppConfig::load(cli.config.as_deref())?;

    match cli.command.unwrap_or(Commands::Serve {
        host: None,
        port: None,
    }) {
        Commands::InitAuth {
            username,
            password,
            device_name,
        } => {
            let state = AppState::initialize(config, CraftoriaPorts::default()).await?;
            let user_id = state.auth.ensure_owner_user(&username, &password).await?;
            let (token, device_id, session_id) = state
                .auth
                .issue_device_session(&user_id, &device_name, "cli", 24 * 30)
                .await?;
            println!("User initialized: {user_id}");
            println!("Device ID:        {device_id}");
            println!("Session ID:       {session_id}");
            println!("Bearer Token:     {token}");
            state.automation.shutdown();
            state.db.shutdown().await;
        }
        Commands::Skill { action } => {
            let state = AppState::initialize(config, CraftoriaPorts::default()).await?;
            let res = craftoria::skills::run_skill_cli(&state.skills, action).await;
            state.automation.shutdown();
            state.db.shutdown().await;
            res?;
        }
        Commands::Agent { action } => {
            let state = AppState::initialize(config, CraftoriaPorts::default()).await?;
            let res = craftoria::agent::run_agent_cli(&state.agents, action).await;
            state.automation.shutdown();
            state.db.shutdown().await;
            res?;
        }
        Commands::Serve { host, port } => {
            if let Some(h) = host {
                config.server.host = h;
            }
            if let Some(p) = port {
                config.server.port = p;
            }
            // Re-enforce non-loopback auth guard after CLI overrides.
            if config.server.deployment_mode == craftoria::core::config::DeploymentMode::Cloud
                || (config.server.host != "127.0.0.1"
                    && config.server.host != "localhost"
                    && config.server.host != "::1")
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
