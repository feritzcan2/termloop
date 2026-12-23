//! Explicit Git fixture support for downstream module tests.
//!
//! This surface is feature-gated so Git subprocess ownership remains in gitio
//! without exposing fixture creation in production builds.

use std::ffi::OsString;
use std::path::Path;

use crate::{GitError, GitOperation, GitRunner};

pub fn initialize_repository(runner: &GitRunner, path: &Path) -> Result<(), GitError> {
    runner.checked(
        GitOperation::CreateRef,
        path,
        ["init", "--initial-branch=main"],
    )?;
    commit_empty(runner, path, "fixture")?;
    // Provisioning fetches the base branch from its remote before resolving it,
    // so the fixture needs a reachable `origin`. Pointing the remote at the
    // repository itself keeps the fixture hermetic: no network, no second
    // checkout, and `refs/remotes/origin/main` always has a real upstream.
    runner.checked(
        GitOperation::CreateRef,
        path,
        [
            OsString::from("remote"),
            OsString::from("add"),
            OsString::from("origin"),
            termloop_platform::subprocess_path_argument(path).into_os_string(),
        ],
    )?;
    update_ref(runner, path, "refs/remotes/origin/main", "HEAD")?;
    Ok(())
}

/// Repoints an existing remote at another local repository so a test can
/// model an upstream that advanced, lost a branch, or disappeared.
pub fn set_remote_url(
    runner: &GitRunner,
    repository: &Path,
    remote: &str,
    url_path: &Path,
) -> Result<(), GitError> {
    runner.checked(
        GitOperation::CreateRef,
        repository,
        [
            OsString::from("remote"),
            OsString::from("set-url"),
            OsString::from(remote),
            termloop_platform::subprocess_path_argument(url_path).into_os_string(),
        ],
    )?;
    Ok(())
}

pub fn update_ref(
    runner: &GitRunner,
    repository: &Path,
    reference: &str,
    target: &str,
) -> Result<(), GitError> {
    runner.checked(
        GitOperation::CreateRef,
        repository,
        [
            OsString::from("update-ref"),
            OsString::from(reference),
            OsString::from(target),
        ],
    )?;
    Ok(())
}

pub fn commit_empty(runner: &GitRunner, repository: &Path, message: &str) -> Result<(), GitError> {
    runner.checked(
        GitOperation::CreateRef,
        repository,
        [
            OsString::from("-c"),
            OsString::from("user.name=TermLoop Fixture"),
            OsString::from("-c"),
            OsString::from("user.email=fixture@termloop.invalid"),
            OsString::from("commit"),
            OsString::from("--allow-empty"),
            OsString::from("-m"),
            OsString::from(message),
        ],
    )?;
    Ok(())
}

pub fn create_branch(runner: &GitRunner, repository: &Path, name: &str) -> Result<(), GitError> {
    runner.checked(
        GitOperation::CreateRef,
        repository,
        [OsString::from("branch"), OsString::from(name)],
    )?;
    Ok(())
}

pub fn checkout_new_branch(
    runner: &GitRunner,
    repository: &Path,
    name: &str,
) -> Result<(), GitError> {
    runner.checked(
        GitOperation::CreateRef,
        repository,
        [
            OsString::from("checkout"),
            OsString::from("-b"),
            OsString::from(name),
        ],
    )?;
    Ok(())
}

pub fn detach_head(runner: &GitRunner, repository: &Path) -> Result<(), GitError> {
    runner.checked(
        GitOperation::CreateRef,
        repository,
        ["checkout", "--detach"],
    )?;
    Ok(())
}

/// Checks out an existing branch or commit, leaving a HEAD reflog entry the
/// way a user switching branches would.
pub fn checkout(runner: &GitRunner, repository: &Path, target: &str) -> Result<(), GitError> {
    runner.checked(
        GitOperation::CreateRef,
        repository,
        [OsString::from("checkout"), OsString::from(target)],
    )?;
    Ok(())
}

pub fn stage_path(
    runner: &GitRunner,
    repository: &Path,
    path: &std::ffi::OsStr,
) -> Result<(), GitError> {
    runner.checked(
        GitOperation::CreateRef,
        repository,
        [OsString::from("add"), OsString::from("--"), path.to_owned()],
    )?;
    Ok(())
}

pub fn commit_all(runner: &GitRunner, repository: &Path, message: &str) -> Result<(), GitError> {
    runner.checked(
        GitOperation::CreateRef,
        repository,
        [OsString::from("add"), OsString::from("-A")],
    )?;
    runner.checked(
        GitOperation::CreateRef,
        repository,
        [
            OsString::from("-c"),
            OsString::from("user.name=TermLoop Fixture"),
            OsString::from("-c"),
            OsString::from("user.email=fixture@termloop.invalid"),
            OsString::from("commit"),
            OsString::from("-m"),
            OsString::from(message),
        ],
    )?;
    Ok(())
}

/// One commit object as Git shows it, headers included.
pub fn read_commit(
    runner: &GitRunner,
    repository: &Path,
    commit: &str,
) -> Result<String, GitError> {
    let outcome = runner.checked(
        GitOperation::CreateRef,
        repository,
        ["cat-file", "commit", commit],
    )?;
    Ok(String::from_utf8_lossy(&outcome.stdout).into_owned())
}

pub fn merge_fast_forward(
    runner: &GitRunner,
    repository: &Path,
    branch: &str,
) -> Result<(), GitError> {
    runner.checked(
        GitOperation::CreateRef,
        repository,
        [
            OsString::from("merge"),
            OsString::from("--ff-only"),
            OsString::from(branch),
        ],
    )?;
    Ok(())
}

pub fn reset_hard(runner: &GitRunner, repository: &Path) -> Result<(), GitError> {
    runner.checked(GitOperation::CreateRef, repository, ["reset", "--hard"])?;
    Ok(())
}

pub fn clean_untracked(runner: &GitRunner, repository: &Path) -> Result<(), GitError> {
    runner.checked(GitOperation::CreateRef, repository, ["clean", "-fd"])?;
    Ok(())
}

/// Sets one repository-local config value, such as a fixture identity or a
/// disabled hooks path, without touching global or system config.
pub fn set_config(
    runner: &GitRunner,
    repository: &Path,
    key: &str,
    value: &str,
) -> Result<(), GitError> {
    runner.checked(GitOperation::CreateRef, repository, ["config", key, value])?;
    Ok(())
}

/// Turns an existing empty directory into a bare repository that a fixture
/// can push to.
pub fn initialize_bare_repository(runner: &GitRunner, path: &Path) -> Result<(), GitError> {
    runner.checked(
        GitOperation::CreateRef,
        path,
        ["init", "--quiet", "--bare", "--initial-branch=main"],
    )?;
    Ok(())
}

/// Pushes local branches to a remote, for example a bare fixture upstream.
pub fn push_branches(
    runner: &GitRunner,
    repository: &Path,
    remote: &str,
    branches: &[&str],
) -> Result<(), GitError> {
    let mut args = vec![
        OsString::from("push"),
        OsString::from("--quiet"),
        OsString::from(remote),
    ];
    args.extend(branches.iter().map(OsString::from));
    runner.checked(GitOperation::CreateRef, repository, args)?;
    Ok(())
}

/// Runs any Git command in a fixture repository, with a fixed identity, and
/// returns what it printed. A failing command, such as a cherry-pick that
/// conflicts, is an error.
pub fn git(runner: &GitRunner, repository: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
    let identity = [
        "-c",
        "user.name=TermLoop Fixture",
        "-c",
        "user.email=fixture@termloop.invalid",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "core.editor=true",
        "-c",
        "core.autocrlf=false",
    ];
    runner
        .checked(
            GitOperation::CreateRef,
            repository,
            identity.iter().chain(args).map(OsString::from),
        )
        .map(|outcome| outcome.stdout)
}
