use std::path::{Path, PathBuf};

use termloop_domain::ProvisioningFailureKind;
use termloop_gitio::{
    GitError, GitFailureKind, GitOperation, GitRefName, RegisteredPathState, WorktreeFacts,
};

use crate::CoreError;

pub(super) fn local_branch_ref(branch_name: &str) -> Result<GitRefName, CoreError> {
    // Git accepts `refs/heads/HEAD` as a ref name, but porcelain commands
    // interpret the short `HEAD` token as the symbolic ref and create a
    // detached worktree. Leading dashes are likewise not branch shorthands.
    if branch_name == "HEAD" || branch_name.starts_with('-') {
        return Err(CoreError::InvalidParams("branchName".into()));
    }
    let mut reference = b"refs/heads/".to_vec();
    reference.extend_from_slice(branch_name.as_bytes());
    GitRefName::from_bytes(reference).map_err(|_| CoreError::InvalidParams("branchName".into()))
}

pub(super) fn path_string(path: PathBuf, field: &str) -> Result<String, CoreError> {
    path.into_os_string()
        .into_string()
        .map_err(|_| CoreError::InvalidParams(field.into()))
}

pub(super) fn path_entry_is_absent(path: &Path) -> bool {
    matches!(
        termloop_platform::path_entry_state(path),
        Ok(termloop_platform::PathEntryState::Absent)
    )
}

/// Whether a registered worktree names the exact core-held destination. Git
/// records the drive/plain path form it was handed while core stores the
/// canonical destination (verbatim `\\?\` on Windows), so an existing
/// checkout is matched by canonical filesystem identity; only a registration
/// whose checkout no longer exists falls back to the recorded raw bytes.
pub(super) fn worktree_registered_at(worktree: &WorktreeFacts, destination: &Path) -> bool {
    match &worktree.path_state {
        RegisteredPathState::Present { canonical_path } => canonical_path == destination,
        RegisteredPathState::Missing | RegisteredPathState::NotDirectory => {
            worktree.registered_path == destination
        }
    }
}

pub(super) fn map_git_mutation_error(error: GitError) -> CoreError {
    match error {
        GitError::BranchConflict => CoreError::BranchMutationConflict,
        GitError::PathConflict => CoreError::WorktreePathConflict,
        GitError::WorktreeLocked => CoreError::WorktreeLocked,
        error => map_git_provisioning_error(error),
    }
}

/// A base-branch fetch runs before any ref is resolved for a fresh `create`
/// provisioning. Its failures name the remote, not the repository: a missing
/// upstream branch is the same refusal as a missing local ref, and any
/// transport/auth/timeout failure fails closed as `RemoteUnavailable` so a
/// stale tracking ref is never silently used as the base.
pub(super) fn map_git_fetch_error(error: GitError) -> CoreError {
    match error {
        GitError::RemoteRefMissing => CoreError::BranchNotFound,
        GitError::RemoteUnavailable
        | GitError::Timeout {
            operation: GitOperation::FetchRemoteBranch,
        } => CoreError::RemoteUnavailable,
        error => map_git_provisioning_error(error),
    }
}

/// Keeps which Git step failed, and how, when provisioning has no more specific
/// refusal. Reporting these as an unavailable repository hid the real cause.
pub(super) fn map_git_provisioning_error(error: GitError) -> CoreError {
    match error {
        GitError::CommandFailed {
            operation,
            kind:
                kind @ (GitFailureKind::Exit
                | GitFailureKind::Signal
                | GitFailureKind::Io
                | GitFailureKind::MalformedOutput
                | GitFailureKind::LockContention
                | GitFailureKind::DiskFull),
            ..
        } => CoreError::GitOperationFailed {
            operation: operation.to_string(),
            failure: format!("{kind:?}"),
        },
        GitError::ParseFailed { operation } => CoreError::GitOperationFailed {
            operation: operation.to_string(),
            failure: "ParseFailed".into(),
        },
        error => map_git_observation_error(error),
    }
}

pub(super) fn provisioning_failure_kind(error: &CoreError) -> ProvisioningFailureKind {
    match error {
        CoreError::GitUnavailable => ProvisioningFailureKind::GitUnavailable,
        CoreError::GitUnsupportedVersion => ProvisioningFailureKind::UnsupportedGit,
        CoreError::RepositoryPermissionDenied => ProvisioningFailureKind::PermissionDenied,
        CoreError::RepositoryUnavailable
        | CoreError::RemoteUnavailable
        | CoreError::CorruptRepository
        | CoreError::UnsupportedRepository => ProvisioningFailureKind::RepositoryUnavailable,
        CoreError::BranchHeldByTask { .. }
        | CoreError::TaskBranchAlreadyBound { .. }
        | CoreError::BranchCheckedOutElsewhere { .. }
        | CoreError::BranchMutationConflict
        | CoreError::BranchNotFound => ProvisioningFailureKind::BranchConflict,
        CoreError::WorktreePathHeldByTask { .. } | CoreError::WorktreePathConflict => {
            ProvisioningFailureKind::PathConflict
        }
        CoreError::WorktreeLocked => ProvisioningFailureKind::WorktreeLocked,
        CoreError::GitObservationTimedOut => ProvisioningFailureKind::Timeout,
        CoreError::GitObservationOutputBound => ProvisioningFailureKind::OutputLimit,
        CoreError::WorktreeRecoveryAttention { .. } => ProvisioningFailureKind::RecoveryAttention,
        _ => ProvisioningFailureKind::OperationFailed,
    }
}

pub(super) fn map_repository_input_error(error: GitError) -> CoreError {
    match error {
        GitError::NotRepository => CoreError::InvalidParams("repositoryPath".into()),
        GitError::MissingRegistration => CoreError::RepositoryUnavailable,
        error => map_git_observation_error(error),
    }
}

pub(super) fn map_git_observation_error(error: GitError) -> CoreError {
    match error {
        GitError::GitUnavailable => CoreError::GitUnavailable,
        GitError::UnsupportedVersion { .. } => CoreError::GitUnsupportedVersion,
        GitError::PermissionDenied { .. } => CoreError::RepositoryPermissionDenied,
        GitError::Timeout { .. } => CoreError::GitObservationTimedOut,
        GitError::OutputLimitExceeded { .. } => CoreError::GitObservationOutputBound,
        GitError::CommandFailed {
            kind: GitFailureKind::CorruptRepository | GitFailureKind::InvalidConfiguration,
            ..
        } => CoreError::CorruptRepository,
        GitError::CommandFailed {
            kind: GitFailureKind::UnsupportedRepository,
            ..
        } => CoreError::UnsupportedRepository,
        GitError::CommandFailed {
            kind: GitFailureKind::DubiousOwnership,
            ..
        } => CoreError::RepositoryPermissionDenied,
        _ => CoreError::RepositoryUnavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unnamed_git_failure_keeps_its_step_and_kind() {
        let error = map_git_mutation_error(GitError::CommandFailed {
            operation: GitOperation::AddWorktree,
            kind: GitFailureKind::DiskFull,
            termination: None,
        });
        assert_eq!(
            error.to_string(),
            "Git operation addWorktree failed (DiskFull)"
        );
        assert_eq!(
            provisioning_failure_kind(&error),
            ProvisioningFailureKind::OperationFailed
        );
    }

    #[test]
    fn named_git_failures_keep_their_specific_refusal() {
        assert!(matches!(
            map_git_provisioning_error(GitError::CommandFailed {
                operation: GitOperation::AddWorktree,
                kind: GitFailureKind::CorruptRepository,
                termination: None,
            }),
            CoreError::CorruptRepository
        ));
        assert!(matches!(
            map_git_fetch_error(GitError::RemoteUnavailable),
            CoreError::RemoteUnavailable
        ));
    }
}
