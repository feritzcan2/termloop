//! Primitives for a disposable worktree that stands at one exact commit with
//! a detached HEAD: making that commit available, placing the worktree on it,
//! and returning a used worktree to exactly that commit.
//!
//! The commits come from other people's branches, so nothing here runs code
//! from them: repository hooks are off (a repository may point
//! `core.hooksPath` at a tracked directory) and LFS content is left as
//! pointers instead of being downloaded from an address the commit names.

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use termloop_platform::{CommandOutcome, CommandTermination};

use crate::error::{command_failure, is_permission_denied};
use crate::mutation::process_value;
use crate::repository::{HeadState, parse_oid};
use crate::{GitError, GitOperation, GitRefName, GitRunner, ObjectId};

/// Checking out or cleaning a large tree takes far longer than an
/// observation; this only guards against a hung process.
const DETACHED_CHECKOUT_DEADLINE: Duration = Duration::from_secs(180);
const PRIVATE_REF_PREFIX: &[u8] = b"refs/termloop/";
/// Without this, Git also moves the `refs/remotes/...` ref the remote's
/// configured refspec maps a fetched branch to.
const NO_TRACKING_UPDATE: &[&str] = &["--refmap="];

/// One remote ref and the private local ref its commit is stored under. The
/// destination never is a branch, tag, or remote-tracking ref, so a fetch
/// cannot move anything the user or another fetch works with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateFetch {
    source: Vec<u8>,
    destination: GitRefName,
}

impl PrivateFetch {
    /// The head GitHub publishes for pull request `number`.
    pub fn pull_request_head(number: u64, destination: GitRefName) -> Result<Self, GitError> {
        Self::new(format!("refs/pull/{number}/head").into_bytes(), destination)
    }

    /// The tip of `branch` on the remote.
    pub fn branch(branch: &str, destination: GitRefName) -> Result<Self, GitError> {
        Self::new(format!("refs/heads/{branch}").into_bytes(), destination)
    }

    fn new(source: Vec<u8>, destination: GitRefName) -> Result<Self, GitError> {
        if !destination.as_bytes().starts_with(PRIVATE_REF_PREFIX) {
            return Err(GitError::ParseFailed {
                operation: GitOperation::FetchRemoteBranch,
            });
        }
        Ok(Self {
            source: GitRefName::from_bytes(source)?.as_bytes().to_vec(),
            destination,
        })
    }
}

impl GitRunner {
    /// Fetches each remote ref to its private local ref in one connection,
    /// force-updating it. All or nothing: one missing ref fails the fetch.
    pub fn fetch_private_refs(
        &self,
        repository_path: &Path,
        remote: &[u8],
        fetches: &[PrivateFetch],
    ) -> Result<(), GitError> {
        let refspecs = fetches
            .iter()
            .map(|fetch| {
                let mut refspec = b"+".to_vec();
                refspec.extend_from_slice(&fetch.source);
                refspec.push(b':');
                refspec.extend_from_slice(fetch.destination.as_bytes());
                process_value(&refspec, GitOperation::FetchRemoteBranch)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.fetch_exact_refspecs(
            repository_path,
            NO_TRACKING_UPDATE,
            remote_argument(remote)?,
            refspecs,
        )
    }

    /// Fetches exactly one commit by its full id, where the remote allows it,
    /// to a private local ref.
    pub fn fetch_private_commit(
        &self,
        repository_path: &Path,
        remote: &[u8],
        commit: &ObjectId,
        destination: &GitRefName,
    ) -> Result<(), GitError> {
        if !destination.as_bytes().starts_with(PRIVATE_REF_PREFIX) {
            return Err(GitError::ParseFailed {
                operation: GitOperation::FetchRemoteBranch,
            });
        }
        let mut refspec = b"+".to_vec();
        refspec.extend_from_slice(commit.as_bytes());
        refspec.push(b':');
        refspec.extend_from_slice(destination.as_bytes());
        self.fetch_exact_refspecs(
            repository_path,
            NO_TRACKING_UPDATE,
            remote_argument(remote)?,
            vec![process_value(&refspec, GitOperation::FetchRemoteBranch)?],
        )
    }

    /// Whether the repository holds this exact commit.
    pub fn commit_exists(
        &self,
        repository_path: &Path,
        commit: &ObjectId,
    ) -> Result<bool, GitError> {
        let outcome = self.execute(
            GitOperation::ResolveRef,
            repository_path,
            ["cat-file", "-e", &format!("{}^{{commit}}", commit.as_hex())],
        )?;
        match outcome.termination {
            CommandTermination::Exited { code: 0 } => Ok(true),
            CommandTermination::Exited { code: 1 | 128 } => Ok(false),
            termination => Err(command_failure(
                GitOperation::ResolveRef,
                termination,
                &outcome.stderr,
            )),
        }
    }

    /// The commit's first parent, or `None` for a root commit.
    pub fn first_parent(
        &self,
        repository_path: &Path,
        commit: &ObjectId,
    ) -> Result<Option<ObjectId>, GitError> {
        let outcome = self.execute(
            GitOperation::CommitAncestry,
            repository_path,
            [
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{}^1", commit.as_hex()),
            ],
        )?;
        optional_oid(outcome)
    }

    /// Where `commit` left the nearest of `branches`: Git's merge base of the
    /// commit and all of them together. `None` when they share no history.
    pub fn nearest_merge_base(
        &self,
        repository_path: &Path,
        commit: &ObjectId,
        branches: &[ObjectId],
    ) -> Result<Option<ObjectId>, GitError> {
        if branches.is_empty() {
            return Ok(None);
        }
        let mut args = vec!["merge-base", commit.as_hex()];
        args.extend(branches.iter().map(ObjectId::as_hex));
        optional_oid(self.execute(GitOperation::CommitAncestry, repository_path, args)?)
    }

    /// Adds a worktree at `destination`, which must not exist, with a
    /// detached HEAD at `commit`. A registration Git still keeps for a
    /// checkout that is gone from exactly this path is replaced.
    pub fn add_detached_worktree(
        &self,
        repository_path: &Path,
        destination: &Path,
        commit: &ObjectId,
    ) -> Result<(), GitError> {
        if destination.symlink_metadata().is_ok() {
            return Err(GitError::PathConflict);
        }
        self.detached_mutation(
            GitOperation::AddWorktree,
            repository_path,
            vec![
                "worktree".into(),
                "add".into(),
                "--force".into(),
                "--detach".into(),
                termloop_platform::subprocess_path_argument(destination).into_os_string(),
                commit.as_hex().into(),
            ],
        )
    }

    /// Returns a used worktree to exactly `commit` with a detached HEAD:
    /// tracked files are restored and every other file, ignored ones and
    /// nested repositories included, is removed.
    ///
    /// Destructive, so it first proves the target: `worktree` must itself be
    /// the root of a linked worktree of the repository at
    /// `repository_common_dir`. A directory that lost its `.git` link would
    /// otherwise resolve to whatever repository encloses it.
    pub fn reset_detached_worktree(
        &self,
        worktree: &Path,
        repository_common_dir: &Path,
        commit: &ObjectId,
    ) -> Result<(), GitError> {
        let facts = self.inspect_repository(worktree)?;
        if facts.bare
            || facts.worktree_root.as_deref() != Some(facts.resolved_path.as_path())
            || facts.common_dir != repository_common_dir
            || facts.git_dir == facts.common_dir
        {
            return Err(GitError::MissingRegistration);
        }
        self.detached_mutation(
            GitOperation::ResetWorktree,
            worktree,
            vec![
                "checkout".into(),
                "--quiet".into(),
                "--force".into(),
                "--detach".into(),
                commit.as_hex().into(),
            ],
        )?;
        self.detached_mutation(
            GitOperation::ResetWorktree,
            worktree,
            vec!["clean".into(), "--quiet".into(), "-ffdx".into()],
        )
    }

    /// Whether `worktree` stands at exactly `commit` with a detached HEAD.
    pub fn is_detached_at(&self, worktree: &Path, commit: &ObjectId) -> Result<bool, GitError> {
        Ok(matches!(
            self.inspect_repository(worktree)?.head,
            HeadState::Detached { oid } if oid == *commit
        ))
    }

    fn detached_mutation(
        &self,
        operation: GitOperation,
        cwd: &Path,
        args: Vec<OsString>,
    ) -> Result<(), GitError> {
        let mut hooks_off = OsString::from("core.hooksPath=");
        hooks_off.push(termloop_platform::null_device_path());
        let outcome = self.execute_with_environment(
            operation,
            cwd,
            [OsString::from("-c"), hooks_off].into_iter().chain(args),
            &[("GIT_LFS_SKIP_SMUDGE", "1")],
            DETACHED_CHECKOUT_DEADLINE,
        )?;
        if outcome.success() {
            return Ok(());
        }
        if is_permission_denied(&outcome.stderr) {
            return Err(GitError::PermissionDenied { operation });
        }
        Err(command_failure(
            operation,
            outcome.termination,
            &outcome.stderr,
        ))
    }
}

fn remote_argument(remote: &[u8]) -> Result<OsString, GitError> {
    if remote.is_empty()
        || remote.starts_with(b"-")
        || remote
            .iter()
            .any(|byte| byte.is_ascii_control() || matches!(byte, b' ' | b':'))
    {
        return Err(GitError::ParseFailed {
            operation: GitOperation::FetchRemoteBranch,
        });
    }
    process_value(remote, GitOperation::FetchRemoteBranch)
}

fn optional_oid(outcome: CommandOutcome) -> Result<Option<ObjectId>, GitError> {
    match outcome.termination {
        CommandTermination::Exited { code: 0 } => {
            let line = outcome
                .stdout
                .split(|byte| matches!(byte, b'\n' | b'\r'))
                .next()
                .unwrap_or_default();
            parse_oid(line, GitOperation::CommitAncestry).map(Some)
        }
        CommandTermination::Exited { code: 1 } => Ok(None),
        termination => Err(command_failure(
            GitOperation::CommitAncestry,
            termination,
            &outcome.stderr,
        )),
    }
}
