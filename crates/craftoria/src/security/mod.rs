pub mod approvals;
pub mod audit;
pub mod auth;
pub mod caller;
pub mod path_guard;
pub mod permissions;
pub mod prompt_guard;
pub mod redaction;

pub use approvals::{
    ApprovalDecision, ApprovalRecord, ApprovalService, CreateToolApprovalInput,
    PendingApprovalRequest,
};
pub use audit::{AuditEntry, AuditLogger};
pub use auth::{
    AuthPrincipal, AuthRevocationEvent, AuthService, DeviceRecord, IssueDeviceInput,
    IssuedDeviceSession, LoginInput, PairingCodeIssued,
};
pub use caller::{ActorIdentity, CallerContext};
pub use path_guard::canonicalize_in_workspace;
pub use permissions::{
    PermissionDecision, PermissionEvaluator, PermissionProfileRecord, PermissionRules,
    intersect_profiles, is_profile_broader, restrict_profile_to_tools, validate_permission_rules,
};
pub use prompt_guard::{contains_suspicious_override, wrap_untrusted_content};
pub use redaction::{
    EncryptedVaultSecretStore, InMemorySecretStore, RedactionResult, SecretRedactor,
    SecretReferenceRecord, SecretReferenceSummary, SecretStore, list_secret_reference_summaries,
};
