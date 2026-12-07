pub mod artifacts;
pub mod checkpoint;
pub mod git;
pub mod manager;
pub mod models;
pub mod patch;

pub use artifacts::{ArtifactService, sanitize_artifact_filename};
pub use checkpoint::{CheckpointService, PreparedCheckpoint, sha256_hex};
pub use git::GitService;
pub use manager::WorkspaceService;
pub use models::{
    ArtifactDownload, ArtifactRecord, CheckpointManifest, CheckpointManifestEntry,
    CheckpointRecord, CreateArtifactInput, CreateWorkspaceArtifactInput, CreateWorkspaceInput,
    GitBranchInfo, GitFileStatusEntry, GitLogEntry, GitPushInput, GitStatusReport,
    PatchApplyOutcome, PatchFileSummary, PatchOperation, PatchPreview, RollbackFilePlan,
    RollbackOutcome, RollbackPreview, StructuredFilePatch, StructuredPatchHunk,
    UpdateWorkspaceInput, WorkspaceFileContent, WorkspaceFileEntry, WorkspaceRecord,
    WorkspaceWriteOutcome, atomic_write_bytes,
};
pub use patch::{PatchInput, PatchService};
