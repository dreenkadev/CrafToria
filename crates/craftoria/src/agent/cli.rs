use clap::Subcommand;

use crate::agent::domain::{
    AgentRepository, CreateAgentInput, CreateRoleInput, UpdateAgentExtendedInput, UpdateRoleInput,
};
use crate::core::ids::new_id;

/// Clap subcommands for Agent Registry & Role Management (`E4`, `E5`, `L4`).
#[derive(Debug, Subcommand)]
pub enum AgentCliCommand {
    /// List configured agents (`E5`)
    List {
        #[arg(long)]
        enabled: Option<bool>,
        #[arg(long)]
        include_subagents: bool,
        #[arg(long)]
        json: bool,
    },
    /// Show details of a configured agent (`E5`)
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Create a new configured agent (`E5`)
    Create {
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "role_main")]
        role_id: String,
        #[arg(long)]
        permission_profile_id: Option<String>,
        #[arg(long)]
        workspace_id: Option<String>,
        #[arg(long)]
        preferred_model_id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Update an existing agent (`E5`)
    Update {
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        role_id: Option<String>,
        #[arg(long)]
        permission_profile_id: Option<String>,
        #[arg(long)]
        enabled: Option<bool>,
        #[arg(long)]
        json: bool,
    },
    /// Delete an agent when no active tasks exist (`E5`)
    Delete {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Manage reusable agent roles (`E4`)
    Role {
        #[command(subcommand)]
        action: AgentRoleCliCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum AgentRoleCliCommand {
    List {
        #[arg(long)]
        json: bool,
    },
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        system_prompt: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        default_profile_id: Option<String>,
        #[arg(long)]
        default_model_id: Option<String>,
        #[arg(long = "allow-tool")]
        allowed_tools: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    Update {
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        system_prompt: Option<String>,
        #[arg(long)]
        default_profile_id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Delete {
        id: String,
        #[arg(long)]
        json: bool,
    },
}

pub async fn run_agent_cli(
    agents: &AgentRepository,
    cmd: AgentCliCommand,
) -> Result<(), Box<dyn std::error::Error>> {
    let corr_id = format!("cor_cli_{}", new_id());
    match cmd {
        AgentCliCommand::List {
            enabled,
            include_subagents,
            json,
        } => {
            let (items, _) = agents
                .list_agents_page(enabled, None, include_subagents, None, 100)
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&items)?);
            } else if items.is_empty() {
                println!("No agents configured.");
            } else {
                for a in items {
                    println!(
                        "{} | {} | role={} | profile={} | status={} | enabled={}",
                        a.id,
                        a.name,
                        a.role_id,
                        a.permission_profile_id,
                        a.status.as_str(),
                        a.enabled
                    );
                }
            }
        }
        AgentCliCommand::Show { id, json } => {
            let Some(a) = agents.get_agent(&id).await? else {
                return Err(format!("agent '{id}' not found").into());
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&a)?);
            } else {
                println!("ID:       {}", a.id);
                println!("Name:     {}", a.name);
                println!("Role:     {}", a.role_id);
                println!("Profile:  {}", a.permission_profile_id);
                println!("Status:   {}", a.status.as_str());
                println!("Enabled:  {}", a.enabled);
            }
        }
        AgentCliCommand::Create {
            name,
            role_id,
            permission_profile_id,
            workspace_id,
            preferred_model_id,
            json,
        } => {
            let role = agents
                .get_role(&role_id)
                .await?
                .ok_or_else(|| format!("role '{role_id}' not found"))?;
            let effective_profile = permission_profile_id
                .or(role.default_profile_id)
                .unwrap_or_else(|| "prof_standard".to_string());
            let effective_model = preferred_model_id.or(role.default_model_id);
            let created = agents
                .create_agent_with_correlation(
                    CreateAgentInput {
                        name,
                        role_id,
                        workspace_id,
                        permission_profile_id: effective_profile,
                        preferred_model_id: effective_model,
                        config_json: serde_json::json!({}),
                    },
                    Some(&corr_id),
                )
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&created)?);
            } else {
                println!("Created agent {} ({})", created.id, created.name);
            }
        }
        AgentCliCommand::Update {
            id,
            name,
            role_id,
            permission_profile_id,
            enabled,
            json,
        } => {
            let updated = agents
                .update_agent_extended(
                    &id,
                    UpdateAgentExtendedInput {
                        name,
                        role_id,
                        permission_profile_id,
                        enabled,
                        ..Default::default()
                    },
                    "cli_owner",
                    Some(&corr_id),
                )
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&updated)?);
            } else {
                println!(
                    "Updated agent {} (enabled={}, status={})",
                    updated.id,
                    updated.enabled,
                    updated.status.as_str()
                );
            }
        }
        AgentCliCommand::Delete { id, json } => {
            agents.delete_agent(&id).await?;
            if json {
                println!("{}", serde_json::json!({ "deleted": true, "id": id }));
            } else {
                println!("Deleted agent {id}");
            }
        }
        AgentCliCommand::Role { action } => match action {
            AgentRoleCliCommand::List { json } => {
                let roles = agents.list_roles().await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&roles)?);
                } else {
                    for r in roles {
                        println!(
                            "{} | {} | default_profile={:?} | builtin={}",
                            r.id, r.name, r.default_profile_id, r.is_builtin
                        );
                    }
                }
            }
            AgentRoleCliCommand::Create {
                name,
                system_prompt,
                description,
                default_profile_id,
                default_model_id,
                allowed_tools,
                json,
            } => {
                let tools = if allowed_tools.is_empty() {
                    None
                } else {
                    Some(allowed_tools)
                };
                let created = agents
                    .create_role(CreateRoleInput {
                        name,
                        description,
                        system_prompt,
                        default_model_id,
                        default_profile_id,
                        allowed_tools: tools,
                    })
                    .await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&created)?);
                } else {
                    println!("Created role {} ({})", created.id, created.name);
                }
            }
            AgentRoleCliCommand::Update {
                id,
                name,
                system_prompt,
                default_profile_id,
                json,
            } => {
                let updated = agents
                    .update_role(
                        &id,
                        UpdateRoleInput {
                            name,
                            system_prompt,
                            default_profile_id: default_profile_id.map(Some),
                            ..Default::default()
                        },
                    )
                    .await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&updated)?);
                } else {
                    println!("Updated role {} ({})", updated.id, updated.name);
                }
            }
            AgentRoleCliCommand::Delete { id, json } => {
                agents.delete_role(&id).await?;
                if json {
                    println!("{}", serde_json::json!({ "deleted": true, "id": id }));
                } else {
                    println!("Deleted role {id}");
                }
            }
        },
    }
    Ok(())
}
