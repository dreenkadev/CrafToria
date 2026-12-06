use serde::{Deserialize, Serialize};

use crate::core::error::{CraftoriaError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobType {
    OneTime,
    Recurring,
}

impl JobType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OneTime => "one_time",
            Self::Recurring => "recurring",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw {
            "one_time" => Some(Self::OneTime),
            "recurring" => Some(Self::Recurring),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobTargetType {
    AgentTask,
    Workflow,
    Heartbeat,
}

impl JobTargetType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::AgentTask => "agent_task",
            Self::Workflow => "workflow",
            Self::Heartbeat => "heartbeat",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw {
            "agent_task" => Some(Self::AgentTask),
            "workflow" => Some(Self::Workflow),
            "heartbeat" => Some(Self::Heartbeat),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MisfirePolicy {
    #[default]
    Skip,
    RunOnce,
}

impl MisfirePolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::RunOnce => "run_once",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw {
            "skip" => Some(Self::Skip),
            "run_once" => Some(Self::RunOnce),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Active,
    Paused,
    Completed,
    Disabled,
}

impl JobStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Disabled => "disabled",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw {
            "active" => Some(Self::Active),
            "paused" => Some(Self::Paused),
            "completed" => Some(Self::Completed),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledJobRecord {
    pub id: String,
    pub name: String,
    pub job_type: JobType,
    pub cron_expr: Option<String>,
    pub timezone: String,
    pub target_type: JobTargetType,
    pub target_id: String,
    pub payload_json: serde_json::Value,
    pub misfire_policy: MisfirePolicy,
    pub status: JobStatus,
    pub next_run_at: Option<String>,
    pub last_run_at: Option<String>,
    pub retry_count: u32,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateScheduledJobInput {
    pub name: String,
    pub job_type: JobType,
    pub cron_expr: Option<String>,
    pub run_at: Option<String>,
    pub interval_secs: Option<u64>,
    #[serde(default = "default_utc_tz")]
    pub timezone: String,
    pub target_type: JobTargetType,
    pub target_id: String,
    #[serde(default = "default_empty_obj")]
    pub payload_json: serde_json::Value,
    #[serde(default)]
    pub misfire_policy: MisfirePolicy,
    #[serde(default)]
    pub run_if_past: bool,
}

fn default_utc_tz() -> String {
    "UTC".to_string()
}

fn default_empty_obj() -> serde_json::Value {
    serde_json::json!({})
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UpdateScheduledJobInput {
    pub name: Option<String>,
    pub cron_expr: Option<Option<String>>,
    pub run_at: Option<String>,
    pub interval_secs: Option<u64>,
    pub timezone: Option<String>,
    pub payload_json: Option<serde_json::Value>,
    pub misfire_policy: Option<MisfirePolicy>,
    pub status: Option<JobStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobTriggerOutcome {
    pub job_id: String,
    pub task_id: Option<String>,
    pub workflow_run_id: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookActionType {
    AgentTask,
    Workflow,
    Notification,
}

impl HookActionType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::AgentTask => "agent_task",
            Self::Workflow => "workflow",
            Self::Notification => "notification",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw {
            "agent_task" => Some(Self::AgentTask),
            "workflow" => Some(Self::Workflow),
            "notification" => Some(Self::Notification),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventHookRecord {
    pub id: String,
    pub name: String,
    pub event_type: String,
    pub filter_json: serde_json::Value,
    pub action_type: HookActionType,
    pub target_id: String,
    pub max_depth: u32,
    pub enabled: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateEventHookInput {
    pub name: String,
    pub event_type: String,
    #[serde(default = "default_empty_obj")]
    pub filter_json: serde_json::Value,
    pub action_type: HookActionType,
    pub target_id: String,
    pub max_depth: Option<u32>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UpdateEventHookInput {
    pub event_type: Option<String>,
    pub filter_json: Option<serde_json::Value>,
    pub max_depth: Option<u32>,
    pub enabled: Option<bool>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookExecutionRecord {
    pub id: String,
    pub hook_id: String,
    pub trigger_event_id: String,
    pub causation_id: Option<String>,
    pub depth: u32,
    pub status: String,
    pub target_task_id: Option<String>,
    pub target_workflow_run_id: Option<String>,
    pub error_text: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookTargetType {
    AgentTask,
    Workflow,
}

impl WebhookTargetType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::AgentTask => "agent_task",
            Self::Workflow => "workflow",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw {
            "agent_task" => Some(Self::AgentTask),
            "workflow" => Some(Self::Workflow),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookRecord {
    pub id: String,
    pub name: String,
    pub route_token: String,
    pub ingress_path: String,
    pub secret_ref_id: String,
    pub masked_secret_preview: Option<String>,
    pub target_type: WebhookTargetType,
    pub target_id: String,
    pub enabled: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateWebhookInput {
    pub name: String,
    pub target_type: WebhookTargetType,
    pub target_id: String,
    pub secret: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UpdateWebhookInput {
    pub enabled: Option<bool>,
    pub secret: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookIngressOutcome {
    pub webhook_id: String,
    pub task_id: Option<String>,
    pub workflow_run_id: Option<String>,
    pub status: String,
    pub deduplicated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeartbeatStatus {
    Triggered,
    NoOpIdle,
    BudgetPaused,
    SkippedOverlap,
    AgentDisabled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatTickResult {
    pub agent_id: String,
    pub status: HeartbeatStatus,
    pub task_id: Option<String>,
    pub reason: String,
}

pub fn ensure_json_object(val: &serde_json::Value, field: &str) -> Result<()> {
    if !val.is_object() {
        return Err(CraftoriaError::validation_field(
            "INVALID_JSON_OBJECT",
            field,
            format!("{field} must be a JSON object"),
            format!("{field} must be a JSON object"),
        ));
    }
    Ok(())
}
