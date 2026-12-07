use serde::{Deserialize, Serialize};

/// Authoritative 9-state lifecycle for `tasks.status` (`CRAFTORIA-AGENT-RUNTIME-DESIGN.md` Section 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TaskStatus {
    Created,
    Planning,
    AwaitingApproval,
    Running,
    Paused,
    WaitingForInput,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Created => "CREATED",
            Self::Planning => "PLANNING",
            Self::AwaitingApproval => "AWAITING_APPROVAL",
            Self::Running => "RUNNING",
            Self::Paused => "PAUSED",
            Self::WaitingForInput => "WAITING_FOR_INPUT",
            Self::Completed => "COMPLETED",
            Self::Failed => "FAILED",
            Self::Cancelled => "CANCELLED",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "CREATED" => Some(Self::Created),
            "PLANNING" => Some(Self::Planning),
            "AWAITING_APPROVAL" => Some(Self::AwaitingApproval),
            "RUNNING" => Some(Self::Running),
            "PAUSED" => Some(Self::Paused),
            "WAITING_FOR_INPUT" => Some(Self::WaitingForInput),
            "COMPLETED" => Some(Self::Completed),
            "FAILED" => Some(Self::Failed),
            "CANCELLED" => Some(Self::Cancelled),
            _ => None,
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    pub fn can_transition_to(&self, next: Self) -> bool {
        use TaskStatus::*;
        if *self == next {
            return true;
        }
        matches!(
            (*self, next),
            (Created, Planning)
                | (Created, Cancelled)
                | (Created, Failed)
                | (Planning, Running)
                | (Planning, Paused)
                | (Planning, Failed)
                | (Planning, Cancelled)
                | (Running, AwaitingApproval)
                | (Running, WaitingForInput)
                | (Running, Paused)
                | (Running, Completed)
                | (Running, Failed)
                | (Running, Cancelled)
                | (AwaitingApproval, Running)
                | (AwaitingApproval, Failed)
                | (AwaitingApproval, Cancelled)
                | (WaitingForInput, Running)
                | (WaitingForInput, Paused)
                | (WaitingForInput, Failed)
                | (WaitingForInput, Cancelled)
                | (Paused, Running)
                | (Paused, Cancelled)
                | (Paused, Failed)
                | (Failed, Planning)
                | (Failed, Running)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Active,
    Paused,
    Archived,
}

impl SessionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Archived => "archived",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "active" => Some(Self::Active),
            "paused" => Some(Self::Paused),
            "archived" => Some(Self::Archived),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
    System,
    Tool,
}

impl MessageRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::System => "system",
            Self::Tool => "tool",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "user" => Some(Self::User),
            "assistant" => Some(Self::Assistant),
            "system" => Some(Self::System),
            "tool" => Some(Self::Tool),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    Low,
    Medium,
    High,
    Prohibited,
}

impl RiskTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Prohibited => "prohibited",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            "prohibited" => Some(Self::Prohibited),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultRiskPolicy {
    AutoLow,
    AskMedium,
    AskAll,
    DenyAll,
}

impl DefaultRiskPolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::AutoLow => "auto_low",
            Self::AskMedium => "ask_medium",
            Self::AskAll => "ask_all",
            Self::DenyAll => "deny_all",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "auto_low" => Some(Self::AutoLow),
            "ask_medium" => Some(Self::AskMedium),
            "ask_all" => Some(Self::AskAll),
            "deny_all" => Some(Self::DenyAll),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderType {
    Openai,
    Anthropic,
    OpenaiCompatible,
    Ollama,
    Custom,
}

impl ProviderType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::OpenaiCompatible => "openai_compatible",
            Self::Ollama => "ollama",
            Self::Custom => "custom",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "openai" => Some(Self::Openai),
            "anthropic" => Some(Self::Anthropic),
            "openai_compatible" => Some(Self::OpenaiCompatible),
            "ollama" => Some(Self::Ollama),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderHealth {
    Unknown,
    Healthy,
    Degraded,
    Unreachable,
}

impl ProviderHealth {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Healthy => "healthy",
            Self::Degraded => "degraded",
            Self::Unreachable => "unreachable",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "unknown" => Some(Self::Unknown),
            "healthy" => Some(Self::Healthy),
            "degraded" => Some(Self::Degraded),
            "unreachable" => Some(Self::Unreachable),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolExecutionStatus {
    Pending,
    Approved,
    Denied,
    Running,
    Succeeded,
    Failed,
    TimedOut,
}

impl ToolExecutionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
    Cancelled,
}

impl ApprovalStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "denied" => Some(Self::Denied),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Idle,
    Running,
    Paused,
    Waiting,
    Failed,
    Disabled,
}

impl AgentStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Waiting => "waiting",
            Self::Failed => "failed",
            Self::Disabled => "disabled",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "idle" => Some(Self::Idle),
            "running" => Some(Self::Running),
            "paused" => Some(Self::Paused),
            "waiting" => Some(Self::Waiting),
            "failed" => Some(Self::Failed),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }

    pub fn can_transition_to(&self, next: Self) -> bool {
        use AgentStatus::*;
        if *self == next {
            return true;
        }
        matches!(
            (*self, next),
            (Idle, Running)
                | (Idle, Disabled)
                | (Running, Idle)
                | (Running, Paused)
                | (Running, Waiting)
                | (Running, Failed)
                | (Running, Disabled)
                | (Paused, Running)
                | (Paused, Idle)
                | (Paused, Failed)
                | (Paused, Disabled)
                | (Waiting, Running)
                | (Waiting, Paused)
                | (Waiting, Idle)
                | (Waiting, Failed)
                | (Waiting, Disabled)
                | (Failed, Idle)
                | (Failed, Running)
                | (Failed, Disabled)
                | (Disabled, Idle)
        )
    }
}

/// Authoritative 8-state lifecycle for `subagent_runs.status` (`E7`, `CRAFTORIA-DATABASE-SCHEMA.md` L718).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SubagentRunStatus {
    Created,
    Running,
    Paused,
    WaitingForInput,
    AwaitingApproval,
    Completed,
    Failed,
    Cancelled,
}

impl SubagentRunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Created => "CREATED",
            Self::Running => "RUNNING",
            Self::Paused => "PAUSED",
            Self::WaitingForInput => "WAITING_FOR_INPUT",
            Self::AwaitingApproval => "AWAITING_APPROVAL",
            Self::Completed => "COMPLETED",
            Self::Failed => "FAILED",
            Self::Cancelled => "CANCELLED",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "CREATED" => Some(Self::Created),
            "RUNNING" => Some(Self::Running),
            "PAUSED" => Some(Self::Paused),
            "WAITING_FOR_INPUT" => Some(Self::WaitingForInput),
            "AWAITING_APPROVAL" => Some(Self::AwaitingApproval),
            "COMPLETED" => Some(Self::Completed),
            "FAILED" => Some(Self::Failed),
            "CANCELLED" => Some(Self::Cancelled),
            _ => None,
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    pub fn from_task_status(task_status: TaskStatus) -> Self {
        match task_status {
            TaskStatus::Created | TaskStatus::Planning => Self::Created,
            TaskStatus::AwaitingApproval => Self::AwaitingApproval,
            TaskStatus::Running => Self::Running,
            TaskStatus::Paused => Self::Paused,
            TaskStatus::WaitingForInput => Self::WaitingForInput,
            TaskStatus::Completed => Self::Completed,
            TaskStatus::Failed => Self::Failed,
            TaskStatus::Cancelled => Self::Cancelled,
        }
    }

    pub fn can_transition_to(&self, next: Self) -> bool {
        use SubagentRunStatus::*;
        if *self == next {
            return true;
        }
        matches!(
            (*self, next),
            (Created, Running)
                | (Created, Paused)
                | (Created, Failed)
                | (Created, Cancelled)
                | (Running, Paused)
                | (Running, WaitingForInput)
                | (Running, AwaitingApproval)
                | (Running, Completed)
                | (Running, Failed)
                | (Running, Cancelled)
                | (Paused, Running)
                | (Paused, Failed)
                | (Paused, Cancelled)
                | (WaitingForInput, Running)
                | (WaitingForInput, Paused)
                | (WaitingForInput, Failed)
                | (WaitingForInput, Cancelled)
                | (AwaitingApproval, Running)
                | (AwaitingApproval, Failed)
                | (AwaitingApproval, Cancelled)
                | (Failed, Created)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceDomain {
    Agent,
    World,
    Progression,
    Security,
    Infra,
}

impl SourceDomain {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::World => "world",
            Self::Progression => "progression",
            Self::Security => "security",
            Self::Infra => "infra",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_state_machine_enforces_valid_and_terminal_transitions() {
        assert!(TaskStatus::Created.can_transition_to(TaskStatus::Planning));
        assert!(TaskStatus::Planning.can_transition_to(TaskStatus::Running));
        assert!(TaskStatus::Running.can_transition_to(TaskStatus::AwaitingApproval));
        assert!(TaskStatus::Running.can_transition_to(TaskStatus::WaitingForInput));
        assert!(TaskStatus::Running.can_transition_to(TaskStatus::Paused));
        assert!(TaskStatus::Running.can_transition_to(TaskStatus::Completed));

        // Terminal COMPLETED and CANCELLED cannot regress to RUNNING
        assert!(!TaskStatus::Completed.can_transition_to(TaskStatus::Running));
        assert!(!TaskStatus::Cancelled.can_transition_to(TaskStatus::Running));
        assert!(TaskStatus::Failed.can_transition_to(TaskStatus::Planning));
        assert!(!TaskStatus::Created.can_transition_to(TaskStatus::Completed));
    }

    #[test]
    fn subagent_and_agent_state_machines_enforce_valid_transitions() {
        assert!(SubagentRunStatus::Created.can_transition_to(SubagentRunStatus::Running));
        assert!(SubagentRunStatus::Running.can_transition_to(SubagentRunStatus::Paused));
        assert!(SubagentRunStatus::Running.can_transition_to(SubagentRunStatus::AwaitingApproval));
        assert!(SubagentRunStatus::Running.can_transition_to(SubagentRunStatus::WaitingForInput));
        assert!(SubagentRunStatus::Running.can_transition_to(SubagentRunStatus::Completed));
        assert!(SubagentRunStatus::Running.can_transition_to(SubagentRunStatus::Failed));
        assert!(SubagentRunStatus::Running.can_transition_to(SubagentRunStatus::Cancelled));

        assert!(!SubagentRunStatus::Completed.can_transition_to(SubagentRunStatus::Running));
        assert!(!SubagentRunStatus::Failed.can_transition_to(SubagentRunStatus::Running));
        assert!(!SubagentRunStatus::Cancelled.can_transition_to(SubagentRunStatus::Paused));
        assert!(SubagentRunStatus::Completed.is_terminal());
        assert!(SubagentRunStatus::Failed.is_terminal());
        assert!(SubagentRunStatus::Cancelled.is_terminal());
        assert!(!SubagentRunStatus::Running.is_terminal());

        assert_eq!(
            SubagentRunStatus::from_task_status(TaskStatus::Planning),
            SubagentRunStatus::Created
        );
        assert_eq!(
            SubagentRunStatus::from_task_status(TaskStatus::Completed),
            SubagentRunStatus::Completed
        );

        assert!(AgentStatus::Idle.can_transition_to(AgentStatus::Running));
        assert!(AgentStatus::Running.can_transition_to(AgentStatus::Idle));
        assert!(!AgentStatus::Disabled.can_transition_to(AgentStatus::Running));
    }
}
