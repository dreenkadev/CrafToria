use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};

use crate::core::ids::new_id;
use crate::skills::model::{SkillDiscoveryQuery, SkillSourceType, UpdateSkillInput};
use crate::skills::service::SkillService;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliSkillSourceType {
    Custom,
    Imported,
}

impl From<CliSkillSourceType> for SkillSourceType {
    fn from(value: CliSkillSourceType) -> Self {
        match value {
            CliSkillSourceType::Custom => Self::Custom,
            CliSkillSourceType::Imported => Self::Imported,
        }
    }
}

/// Clap subcommands for Skill Management (`C5`, `L4`).
#[derive(Debug, Subcommand)]
pub enum SkillCliCommand {
    /// List or search installed skills (`C4`, `C5`)
    List {
        #[arg(long)]
        enabled: Option<bool>,
        #[arg(long)]
        q: Option<String>,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show detailed metadata, validation status, and resources for a skill (`C5`)
    Show {
        id_or_name: String,
        #[arg(long)]
        json: bool,
    },
    /// Install a skill from a local `SKILL.md` file or directory (`C5`, runs `C6`)
    Install {
        path: PathBuf,
        #[arg(long, value_enum, default_value_t = CliSkillSourceType::Imported)]
        source_type: CliSkillSourceType,
        #[arg(long)]
        json: bool,
    },
    /// Re-run `C6` validation on an installed skill
    Validate {
        id_or_name: String,
        #[arg(long)]
        json: bool,
    },
    /// Enable a validated skill (`C5`)
    Enable {
        id_or_name: String,
        #[arg(long)]
        confirm_permissions: bool,
        #[arg(long)]
        json: bool,
    },
    /// Disable an installed skill (`C5`)
    Disable {
        id_or_name: String,
        #[arg(long)]
        json: bool,
    },
    /// Remove a non-builtin skill (`C5`)
    Delete {
        id_or_name: String,
        #[arg(long)]
        json: bool,
    },
}

pub async fn run_skill_cli(
    service: &SkillService,
    cmd: SkillCliCommand,
) -> Result<(), Box<dyn std::error::Error>> {
    let corr_id = format!("cor_cli_{}", new_id());
    match cmd {
        SkillCliCommand::List {
            enabled,
            q,
            category,
            tag,
            json,
        } => {
            let hits = service
                .list_and_search(SkillDiscoveryQuery {
                    q,
                    enabled,
                    category,
                    tag,
                    limit: 100,
                    ..Default::default()
                })
                .await?;
            if json {
                let items: Vec<_> = hits.into_iter().map(|h| h.skill).collect();
                println!("{}", serde_json::to_string_pretty(&items)?);
            } else if hits.is_empty() {
                println!("No skills found.");
            } else {
                for h in hits {
                    let s = h.skill;
                    println!(
                        "{} | {} (v{}) | source={} | valid={:?} | approval={:?} | enabled={}",
                        s.id,
                        s.name,
                        s.version,
                        s.source_type,
                        s.validation_status,
                        s.approval_status,
                        s.enabled
                    );
                }
            }
        }
        SkillCliCommand::Show { id_or_name, json } => {
            let details = service.get_skill_details(&id_or_name).await?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "skill": details.skill,
                        "resources": details.resources,
                        "content_markdown": details.content_markdown,
                    }))?
                );
            } else {
                println!("ID:         {}", details.skill.id);
                println!("Name:       {}", details.skill.name);
                println!("Version:    {}", details.skill.version);
                println!("Source:     {}", details.skill.source_type);
                println!("Validation: {:?}", details.skill.validation_status);
                println!("Approval:   {:?}", details.skill.approval_status);
                println!("Enabled:    {}", details.skill.enabled);
                println!("File:       {}", details.skill.file_path);
                if !details.resources.is_empty() {
                    println!("Resources:");
                    for r in &details.resources {
                        println!("  - {} ({} bytes)", r.relative_path, r.size_bytes);
                    }
                }
            }
        }
        SkillCliCommand::Install {
            path,
            source_type,
            json,
        } => {
            let outcome = service
                .install_from_path("cli_owner", &path, source_type.into(), &corr_id)
                .await?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "skill": outcome.skill,
                        "report": outcome.report,
                    }))?
                );
            } else {
                println!(
                    "Installed skill '{}' ({}) — validation={:?}, enabled={}, requires_approval={}",
                    outcome.skill.name,
                    outcome.skill.id,
                    outcome.skill.validation_status,
                    outcome.skill.enabled,
                    outcome.report.requires_approval
                );
            }
        }
        SkillCliCommand::Validate { id_or_name, json } => {
            let (skill, report) = service
                .revalidate_skill("cli_owner", &id_or_name, &corr_id)
                .await?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "skill": skill,
                        "report": report,
                    }))?
                );
            } else {
                println!(
                    "Skill '{}' ({}): validation={:?}, errors={}, warnings={}",
                    skill.name,
                    skill.id,
                    report.validation_status,
                    report.errors.len(),
                    report.warnings.len()
                );
            }
        }
        SkillCliCommand::Enable {
            id_or_name,
            confirm_permissions,
            json,
        } => {
            let updated = service
                .update_skill(
                    "cli_owner",
                    &id_or_name,
                    UpdateSkillInput {
                        enabled: Some(true),
                        confirm_permissions,
                        ..Default::default()
                    },
                    &corr_id,
                )
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&updated)?);
            } else {
                println!("Enabled skill '{}' ({}).", updated.name, updated.id);
            }
        }
        SkillCliCommand::Disable { id_or_name, json } => {
            let updated = service
                .update_skill(
                    "cli_owner",
                    &id_or_name,
                    UpdateSkillInput {
                        enabled: Some(false),
                        ..Default::default()
                    },
                    &corr_id,
                )
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&updated)?);
            } else {
                println!("Disabled skill '{}' ({}).", updated.name, updated.id);
            }
        }
        SkillCliCommand::Delete { id_or_name, json } => {
            service
                .delete_skill("cli_owner", &id_or_name, &corr_id)
                .await?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "deleted": true,
                        "skill": id_or_name,
                    }))?
                );
            } else {
                println!("Deleted skill '{id_or_name}'.");
            }
        }
    }
    Ok(())
}
