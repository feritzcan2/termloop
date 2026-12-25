#![forbid(unsafe_code)]

mod agent_repository;
mod branch_commits;
mod branch_landings;
mod changes;
mod clone;
mod command;
mod commit_changes;
mod detached_worktree;
mod error;
mod health;
mod mutation;
mod patch_id;
mod path_history;
mod pre_image;
mod prepared_commit;
mod private_git;
mod remote;
mod remote_credential;
mod repair;
mod repository;
mod source_control;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod tree_files;
mod workspace_repository;
mod worktree;
mod worktree_branches;

pub use agent_repository::{
    AgentBranch, AgentGitCommand, AgentGitOutput, AgentRepository, FetchSource, LandedCommits,
    LandingMethod,
};
pub use branch_commits::{
    BRANCH_COMMIT_OBSERVATION_DEADLINE, BranchCommitState, BranchCommitSummaryBatchObservation,
    BranchCommitSummaryObservation, BranchCommitSummaryRequest, BranchCommitUnavailable,
};
pub use branch_landings::{BranchLanding, BranchLandingObservation};
pub use changes::{
    CHANGE_DIFF_MAX_BYTES, CHANGE_DIFF_MAX_LINES, CHANGE_LIST_MAX_ENTRIES, WorktreeChangeEntry,
    WorktreeChangeKind, WorktreeChangeSide, WorktreeChangesObservation, WorktreeDiffContent,
    WorktreeDiffObservation,
};
pub use clone::{CLONE_GIT_DEADLINE, CloneSource};
pub use command::{
    CLEANUP_GIT_MUTATION_DEADLINE, CLEANUP_GIT_SUBPROCESS_DEADLINE,
    CLEANUP_GIT_WORKTREE_REMOVAL_DEADLINE, GitCapabilities, GitRunner, GitVersion,
    HEALTH_GIT_SUBPROCESS_DEADLINE,
};
pub use commit_changes::{
    BRANCH_COMMIT_LIST_MAX_ENTRIES, BranchCommit, BranchCommitListObservation,
    COMMIT_CHANGE_LIST_MAX_ENTRIES, CommitChangeEntry, CommitChangesObservation,
};
pub use detached_worktree::PrivateFetch;
pub use error::{GitError, GitFailureKind, GitOperation, SourceControlRejection};
pub use health::{
    ChangeState, ContentState, LockState, SubmoduleFacts, SubmoduleState, UpstreamState,
    WorktreeHealthObservation, WorktreeObservationBudget, WorktreeStatusFacts,
};
pub use mutation::{FETCH_GIT_DEADLINE, GitReflogMessage, RefRecoveryFacts, ReflogEntry};
pub use path_history::{HistoryCommit, HistoryObservation, PATH_HISTORY_MAX_ENTRIES};
pub use pre_image::{
    CommitPreImageObservation, PRE_IMAGE_MAX_BYTES, PRE_IMAGE_MAX_LINES, PreImageContent,
    PreImageObservation, PreImageRevision,
};
pub use prepared_commit::{
    CommitIdentity, PREPARED_PUSH_DEADLINE, PreparedChange, PreparedFileMode, PreparedRepository,
    PushOutcome, PushTarget, TrackedEntry,
};
pub use remote::{BranchRemoteFacts, RemoteBranchFact, RemoteFact};
pub use remote_credential::GitHubReadCredential;
pub use repair::WorktreeRepairFacts;
pub use repository::{
    GitRefName, HeadState, LocalBranchList, ObjectId, RemoteBranchList, RepositoryFacts,
};
pub use source_control::{
    SOURCE_CONTROL_COMMIT_DEADLINE, SOURCE_CONTROL_INDEX_DEADLINE, SOURCE_CONTROL_NETWORK_DEADLINE,
    SOURCE_CONTROL_STATUS_DEADLINE, SourceControlStatusObservation, SourceControlUpstream,
};
pub use tree_files::{CommitFile, TreeFileLimits, TreeFiles};
pub use workspace_repository::WorkspaceCommit;
pub use worktree::{GitText, RegisteredPathState, WorktreeCheckout, WorktreeFacts, WorktreeMarker};
pub use worktree_branches::{
    WORKTREE_BRANCH_REFLOG_ENTRY_LIMIT, WorktreeBranchEvidence, WorktreeBranchObservation,
    WorktreeBranchObservationSource, WorktreePushedRemoteRefs,
};

pub fn module_name() -> &'static str {
    "gitio"
}
