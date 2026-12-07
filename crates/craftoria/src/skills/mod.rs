pub mod adapter;
pub mod cli;
pub mod discovery;
pub mod frontmatter;
pub mod learning;
pub mod loader;
pub mod model;
pub mod parser;
pub mod repository;
pub mod service;
pub mod tools;
pub mod validator;

pub use adapter::SkillPortAdapter;
pub use cli::{SkillCliCommand, run_skill_cli};
pub use discovery::SkillDiscovery;
pub use learning::{SelfLearningEngine, SkillPatternObservation};
pub use loader::SkillLoader;
pub use model::{
    InstallSkillInput, ParsedSkillDocument, SkillApprovalStatus, SkillDiscoveryHit,
    SkillDiscoveryQuery, SkillLoadScope, SkillPermissionRequest, SkillRecord, SkillResourceEntry,
    SkillResourceFileInput, SkillResourceKind, SkillSourceType, SkillTier1Summary,
    SkillTier2Payload, SkillTier3Resource, SkillValidationReport, SkillValidationStatus,
    UpdateSkillInput, ValidationFinding, ValidationSeverity,
};
pub use parser::{
    is_valid_semver, is_valid_skill_name, parse_skill_markdown, resolve_in_skill_dir,
    scan_skill_resources, truncate_tier1_description,
};
pub use service::{InstallSkillOutcome, SkillDetails, SkillService};
pub use tools::register_skill_tools;
pub use validator::SkillValidator;
