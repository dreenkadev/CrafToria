use std::path::PathBuf;

use clap::Subcommand;

use crate::core::ids::new_id;
use crate::plugins::model::{ApprovePluginInput, InstallPluginInput};
use crate::plugins::service::PluginService;
use crate::sdk::PluginManifest;

/// Clap subcommands for Plugin Lifecycle Management (`L1`, `L4`).
#[derive(Debug, Subcommand)]
pub enum PluginCliCommand {
    /// List installed plugins
    List {
        #[arg(long)]
        state: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show detailed metadata, permissions, and sandbox policy of a plugin
    Show {
        id_or_name: String,
        #[arg(long)]
        json: bool,
    },
    /// Install a plugin from a `manifest.json` file or directory (`enabled = false` by default)
    Install {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Validate a plugin manifest, SDK version, and declared permissions
    Validate {
        id_or_name: String,
        #[arg(long)]
        json: bool,
    },
    /// Explicitly approve or reject a plugin's requested permissions (`I3`)
    Approve {
        id_or_name: String,
        #[arg(long)]
        reject: bool,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Activate a validated & approved plugin (`D1` tool registration)
    Activate {
        id_or_name: String,
        #[arg(long)]
        confirm_permissions: bool,
        #[arg(long)]
        json: bool,
    },
    /// Deactivate an active plugin and unregister its tools
    Deactivate {
        id_or_name: String,
        #[arg(long)]
        json: bool,
    },
    /// Remove a plugin and delete its registered tools
    Remove {
        id_or_name: String,
        #[arg(long)]
        purge: bool,
        #[arg(long)]
        json: bool,
    },
}

pub async fn run_plugin_cli(
    service: &PluginService,
    cmd: PluginCliCommand,
) -> Result<(), Box<dyn std::error::Error>> {
    let corr_id = format!("cor_cli_{}", new_id());
    match cmd {
        PluginCliCommand::List { state, json } => {
            let items = service.list_plugins(state.as_deref()).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&items)?);
            } else if items.is_empty() {
                println!("No plugins installed.");
            } else {
                for p in items {
                    println!(
                        "{} | {} v{} | state={:?} | approval={:?} | enabled={}",
                        p.id, p.name, p.version, p.lifecycle_state, p.approval_status, p.enabled
                    );
                }
            }
        }
        PluginCliCommand::Show { id_or_name, json } => {
            let items = service.list_plugins(None).await?;
            let found = items
                .into_iter()
                .find(|p| p.id == id_or_name || p.name == id_or_name)
                .ok_or_else(|| format!("plugin '{id_or_name}' not found"))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&found)?);
            } else {
                println!("ID:          {}", found.id);
                println!("Name:        {} v{}", found.name, found.version);
                println!("SDK Version: {}", found.sdk_version);
                println!(
                    "State:       {:?} (enabled={})",
                    found.lifecycle_state, found.enabled
                );
                println!("Approval:    {:?}", found.approval_status);
                println!("Permissions: {:?}", found.manifest.permissions);
                println!("Tools:       {}", found.manifest.tools.len());
                if let Some(err) = &found.last_error {
                    println!("Last Error:  {err}");
                }
            }
        }
        PluginCliCommand::Install { path, json } => {
            let (manifest_path, source_dir) = if path.is_dir() {
                (path.join("manifest.json"), Some(path.clone()))
            } else {
                (path.clone(), path.parent().map(|p| p.to_path_buf()))
            };
            let raw = std::fs::read_to_string(&manifest_path)?;
            let manifest: PluginManifest = serde_json::from_str(&raw)?;
            let installed = service
                .install_plugin(
                    InstallPluginInput {
                        manifest,
                        source_dir,
                        task_id: None,
                    },
                    "cli_owner",
                    &corr_id,
                )
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&installed)?);
            } else {
                println!(
                    "Installed plugin {} ({}) in state={:?}, enabled={} (validation & approval required before activation).",
                    installed.id, installed.name, installed.lifecycle_state, installed.enabled
                );
            }
        }
        PluginCliCommand::Validate { id_or_name, json } => {
            let outcome = service
                .validate_plugin(&id_or_name, "cli_owner", &corr_id)
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&outcome)?);
            } else {
                println!(
                    "Validated '{}' -> valid={}, state={:?}, findings={}",
                    outcome.plugin.name,
                    outcome.report.valid,
                    outcome.plugin.lifecycle_state,
                    outcome.report.findings.len()
                );
            }
        }
        PluginCliCommand::Approve {
            id_or_name,
            reject,
            note,
            json,
        } => {
            let updated = service
                .approve_plugin(
                    &id_or_name,
                    ApprovePluginInput {
                        approved: !reject,
                        sandbox_policy: None,
                        note,
                    },
                    "cli_owner",
                    &corr_id,
                )
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&updated)?);
            } else {
                println!(
                    "Plugin '{}' approval={:?}",
                    updated.name, updated.approval_status
                );
            }
        }
        PluginCliCommand::Activate {
            id_or_name,
            confirm_permissions,
            json,
        } => {
            let updated = service
                .activate_plugin(&id_or_name, confirm_permissions, "cli_owner", &corr_id)
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&updated)?);
            } else {
                println!(
                    "Activated plugin '{}' (enabled={}, state={:?})",
                    updated.name, updated.enabled, updated.lifecycle_state
                );
            }
        }
        PluginCliCommand::Deactivate { id_or_name, json } => {
            let updated = service
                .deactivate_plugin(&id_or_name, "cli_owner", &corr_id)
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&updated)?);
            } else {
                println!(
                    "Deactivated plugin '{}' (state={:?})",
                    updated.name, updated.lifecycle_state
                );
            }
        }
        PluginCliCommand::Remove {
            id_or_name,
            purge,
            json,
        } => {
            service
                .remove_plugin(&id_or_name, purge, "cli_owner", &corr_id)
                .await?;
            if json {
                println!(
                    "{}",
                    serde_json::json!({ "removed": id_or_name, "purged": purge })
                );
            } else {
                println!("Removed plugin '{id_or_name}' (purged={purge})");
            }
        }
    }
    Ok(())
}
