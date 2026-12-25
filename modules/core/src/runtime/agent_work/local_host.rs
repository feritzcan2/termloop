//! A stand-in for GitHub's end of requested work, for trials on this machine:
//! new branches go to bare repositories in a folder, and a pull request is
//! only a file there. Everything before that end stays as it is.
//!
//! The feature `local-work-host` compiles it in. No default, release, or
//! packaging build has that feature.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;
use termloop_gitio::{CommitIdentity, PushTarget};
use termloop_providers::{
    GitHubAppContentsAccess, GitHubAppFailure, GitHubRepository, LivePullRequest, NewPullRequest,
    OpenedPullRequest,
};

use super::submission::WorkHost;
use crate::CoreRuntime;
use crate::runtime::playbook_fixer::submission::ChangeHost;

/// Higher than any number a public repository has, so none of its own pull
/// requests is taken for one of these.
const FIRST_NUMBER: u64 = 900_001;
const NUMBERS_MAX: u64 = 1_000;

impl CoreRuntime {
    /// Sends requested work to `<folder>/<owner>/<name>.git`, bare
    /// repositories the caller made, instead of GitHub.
    pub fn keep_work_on_this_machine(&mut self, folder: PathBuf) {
        self.agent_work.host = Some(Arc::new(LocalWorkHost { folder }));
    }
}

struct LocalWorkHost {
    folder: PathBuf,
}

impl LocalWorkHost {
    fn repository(&self, repository: &GitHubRepository) -> PathBuf {
        self.folder
            .join(&repository.owner)
            .join(format!("{}.git", repository.name))
    }

    fn pull_request_file(&self, repository: &GitHubRepository, number: u64) -> PathBuf {
        self.folder
            .join(&repository.owner)
            .join(format!("{}.pulls", repository.name))
            .join(format!("{number}.json"))
    }
}

fn read_line(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.trim().to_owned())
}

impl ChangeHost for LocalWorkHost {
    fn contents_access(
        &self,
        repository: &GitHubRepository,
    ) -> Result<GitHubAppContentsAccess, GitHubAppFailure> {
        Ok(if self.repository(repository).is_dir() {
            GitHubAppContentsAccess::Write
        } else {
            GitHubAppContentsAccess::NotInstalled
        })
    }

    /// Only a fixer asks for one, and none works here.
    fn pull_request(
        &self,
        _: &GitHubRepository,
        _: u64,
    ) -> Result<LivePullRequest, GitHubAppFailure> {
        Err(GitHubAppFailure::Refused)
    }

    fn author(&self, _: &GitHubRepository) -> Result<CommitIdentity, GitHubAppFailure> {
        Ok(CommitIdentity {
            name: "TermLoop trial".into(),
            email: "trial@termloop.invalid".into(),
        })
    }

    fn push_target(
        &self,
        repository: &GitHubRepository,
        branch: &str,
    ) -> Result<PushTarget, GitHubAppFailure> {
        PushTarget::local_for_tests(&self.repository(repository), branch)
            .map_err(|_| GitHubAppFailure::Malformed)
    }
}

impl WorkHost for LocalWorkHost {
    fn may_open_pull_requests(&self, _: &GitHubRepository) -> Result<bool, GitHubAppFailure> {
        Ok(true)
    }

    fn default_branch(&self, repository: &GitHubRepository) -> Result<String, GitHubAppFailure> {
        read_line(&self.repository(repository).join("HEAD"))
            .and_then(|head| head.strip_prefix("ref: refs/heads/").map(str::to_owned))
            .ok_or(GitHubAppFailure::Malformed)
    }

    /// Nothing packs these repositories, so a pushed branch is a file.
    fn branch_commit(
        &self,
        repository: &GitHubRepository,
        branch: &str,
    ) -> Result<Option<String>, GitHubAppFailure> {
        let refs = self.repository(repository).join("refs/heads");
        Ok(read_line(&refs.join(branch)))
    }

    fn open_pull_request(
        &self,
        repository: &GitHubRepository,
        pull_request: &NewPullRequest,
    ) -> Result<OpenedPullRequest, GitHubAppFailure> {
        let head_commit = self
            .branch_commit(repository, &pull_request.head_branch)?
            .ok_or(GitHubAppFailure::Refused)?;
        let number = (FIRST_NUMBER..FIRST_NUMBER + NUMBERS_MAX)
            .find(|number| !self.pull_request_file(repository, *number).exists())
            .ok_or(GitHubAppFailure::Refused)?;
        let file = self.pull_request_file(repository, number);
        let written = json!({
            "number": number,
            "title": pull_request.title,
            "body": pull_request.body,
            "headBranch": pull_request.head_branch,
            "headCommit": head_commit,
            "baseBranch": pull_request.base_branch,
        });
        file.parent()
            .ok_or(GitHubAppFailure::Malformed)
            .and_then(|folder| {
                termloop_platform::ensure_private_directory(folder)
                    .and_then(|()| {
                        termloop_platform::write_private_file(&file, written.to_string().as_bytes())
                    })
                    .map_err(|_| GitHubAppFailure::Refused)
            })?;
        Ok(OpenedPullRequest {
            number,
            head_commit,
        })
    }

    /// The answer of the one that writes the file never gets lost.
    fn find_pull_request(
        &self,
        _: &GitHubRepository,
        _: &NewPullRequest,
    ) -> Result<Option<OpenedPullRequest>, GitHubAppFailure> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
