//! Turning a run's changes into one commit on the pull request's branch.
//!
//! The daemon does all of it, as the server's GitHub App or with the access
//! token an admin stored for the repository's owner: it asks GitHub what
//! the pull request is now, reads the checked change out of the container,
//! commits it in a private repository of its own, asks GitHub again, and
//! pushes. The agent only says when, and gives one line of text.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use termloop_domain::{FIXER_REASON_MAX_BYTES, FIXER_SUMMARY_MAX_BYTES, fold_case};
use termloop_gitio::{
    CommitIdentity, GitError, GitRunner, ObjectId, PreparedChange, PreparedRepository, PushOutcome,
    PushTarget,
};
use termloop_invocation::UnbuiltReason;
use termloop_providers::{
    GitHubAppConnection, GitHubAppContentsAccess, GitHubAppFailure, GitHubRepository,
    GitHubTokenPermission, LivePullRequest,
};

use super::collection::{ChangeLimits, ChangeRefusal, collect_changes};
use crate::runtime::playbook_evaluation::run_container::RunContainer;
use crate::signed_in_accounts::{PRIVATE_ADDRESS_REFUSED, PrivateAddresses, SignedInAccounts};

/// Each question to GitHub; one may take a token request before its own.
pub(crate) const GITHUB_TIMEOUT: Duration = Duration::from_secs(15);
/// Private folders of commits being made, below the state directory.
pub(crate) const CHECKOUTS_FOLDER: &str = "teams-fixer-commits";
/// The commit's subject after `fix: `.
const SUBJECT_MAX_CHARS: usize = 100;
const TRAILER_MAX_CHARS: usize = 100;

/// GitHub, as a submission needs it. All of it acts as the App or with the
/// owner's stored token.
pub(crate) trait ChangeHost: Send + Sync {
    fn contents_access(
        &self,
        repository: &GitHubRepository,
    ) -> Result<GitHubAppContentsAccess, GitHubAppFailure>;
    fn pull_request(
        &self,
        repository: &GitHubRepository,
        number: u64,
    ) -> Result<LivePullRequest, GitHubAppFailure>;
    fn author(&self, repository: &GitHubRepository) -> Result<CommitIdentity, GitHubAppFailure>;
    fn push_target(
        &self,
        repository: &GitHubRepository,
        branch: &str,
    ) -> Result<PushTarget, GitHubAppFailure>;
    /// Whether a push to `branch` (there already, or new) would go around a
    /// protection rule only because of who pushes.
    fn bypasses_protection(
        &self,
        _repository: &GitHubRepository,
        _branch: &str,
        _exists: bool,
    ) -> Result<bool, GitHubAppFailure> {
        Ok(false)
    }
    /// GitHub refused a push made with a stored token for lack of
    /// `permission`; `false` when the App pushed.
    fn token_push_refused(&self, _: &GitHubRepository, _: GitHubTokenPermission) -> bool {
        false
    }
}

/// What a push that GitHub refused says, and what to change.
pub(crate) fn push_refusal(
    host: &(impl ChangeHost + ?Sized),
    repository: &GitHubRepository,
    outcome: PushOutcome,
) -> &'static str {
    let permission = match outcome {
        PushOutcome::Unauthorized => GitHubTokenPermission::Contents,
        PushOutcome::WorkflowsRefused => GitHubTokenPermission::Workflows,
        _ => return "GitHub refused the push, for example because of a branch or push rule",
    };
    match (permission, host.token_push_refused(repository, permission)) {
        (GitHubTokenPermission::Workflows, true) => {
            "GitHub refused the push: the change touches a workflow file, and the stored access token lacks \"Workflows: Read and write\""
        }
        (GitHubTokenPermission::Workflows, false) => {
            "GitHub refused the push: the change touches a workflow file, and the server's App may not write those"
        }
        (_, true) => {
            "GitHub refused the push: the stored access token needs \"Contents: Read and write\" for this repository"
        }
        (_, false) => "GitHub refused the push: the server's App may not write to this repository",
    }
}

/// Nothing is pushed where only the token's own account may.
pub(crate) const PROTECTED_BRANCH: &str =
    "A rule on GitHub protects this branch, and nothing is ever pushed to a protected branch";

impl ChangeHost for GitHubAppConnection {
    fn contents_access(
        &self,
        repository: &GitHubRepository,
    ) -> Result<GitHubAppContentsAccess, GitHubAppFailure> {
        GitHubAppConnection::contents_access(self, repository, GITHUB_TIMEOUT)
    }

    fn pull_request(
        &self,
        repository: &GitHubRepository,
        number: u64,
    ) -> Result<LivePullRequest, GitHubAppFailure> {
        self.live_pull_request(repository, number, GITHUB_TIMEOUT)
    }

    fn author(&self, repository: &GitHubRepository) -> Result<CommitIdentity, GitHubAppFailure> {
        self.bot_author(repository, GITHUB_TIMEOUT)
            .map(|author| CommitIdentity {
                name: author.name,
                email: author.email,
            })
    }

    fn push_target(
        &self,
        repository: &GitHubRepository,
        branch: &str,
    ) -> Result<PushTarget, GitHubAppFailure> {
        let authorization = self.push_authorization(repository, GITHUB_TIMEOUT)?;
        // One push, one token.
        self.forget_push_authorization(repository);
        PushTarget::github(&repository.owner, &repository.name, branch, authorization)
            .map_err(|_| GitHubAppFailure::Malformed)
    }

    fn bypasses_protection(
        &self,
        repository: &GitHubRepository,
        branch: &str,
        exists: bool,
    ) -> Result<bool, GitHubAppFailure> {
        self.push_would_bypass_protection(repository, branch, exists, GITHUB_TIMEOUT)
    }

    fn token_push_refused(
        &self,
        repository: &GitHubRepository,
        permission: GitHubTokenPermission,
    ) -> bool {
        self.note_refused_push(repository, permission)
    }
}

/// The pull request a run may push to, and the branches nothing is pushed
/// to whatever the pull request says.
#[derive(Clone)]
pub(crate) struct ChangeDestination {
    pub(crate) host: Arc<dyn ChangeHost>,
    pub(crate) repository: GitHubRepository,
    pub(crate) pull_request_number: u64,
    /// The commit the step was blocked at.
    pub(crate) head: String,
    /// Every branch the Project tracks or names in its configuration.
    pub(crate) tracked_branches: Vec<String>,
}

impl ChangeDestination {
    /// The branch to push to, as GitHub has the pull request right now.
    /// Blocking: asks GitHub.
    pub(crate) fn branch(&self) -> Result<String, SubmissionFailure> {
        match self.host.contents_access(&self.repository) {
            Ok(GitHubAppContentsAccess::Write) => {}
            Ok(_) => {
                return Err(SubmissionFailure::last(
                    "The server's GitHub App may not write to this repository any more",
                ));
            }
            Err(failure) => return Err(github_failure(failure)),
        }
        let live = self
            .host
            .pull_request(&self.repository, self.pull_request_number)
            .map_err(github_failure)?;
        if !live.open {
            return Err(SubmissionFailure::last(
                "The pull request is not open any more",
            ));
        }
        if !live.same_repository {
            return Err(SubmissionFailure::last(
                "The pull request's branch is not in this repository, so nothing is pushed to it",
            ));
        }
        let branch = fold_case(&live.head_branch);
        if [&live.base_branch, &live.default_branch]
            .into_iter()
            .chain(&self.tracked_branches)
            .any(|kept| fold_case(kept) == branch)
        {
            return Err(SubmissionFailure::last(
                "The pull request's branch is one the Project tracks, and nothing is ever pushed to those",
            ));
        }
        if live.head_commit != self.head {
            return Err(moved());
        }
        if self
            .host
            .bypasses_protection(&self.repository, &live.head_branch, true)
            .map_err(github_failure)?
        {
            return Err(SubmissionFailure::last(PROTECTED_BRANCH));
        }
        Ok(live.head_branch)
    }
}

fn moved() -> SubmissionFailure {
    SubmissionFailure::last(
        "The pull request has a newer commit than the one this run started from",
    )
}

/// Why nothing was pushed, and whether trying again in this run could help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmissionFailure {
    pub reason: String,
    pub(crate) last: bool,
}

impl SubmissionFailure {
    /// The work stopped where nobody can say how far it got.
    pub fn unknown() -> Self {
        Self::last("The submission stopped unexpectedly, so it is not known whether it was pushed")
    }

    pub(crate) fn last(reason: &str) -> Self {
        Self {
            reason: reason.into(),
            last: true,
        }
    }

    pub(crate) fn again(reason: &str) -> Self {
        Self {
            reason: reason.into(),
            last: false,
        }
    }
}

impl From<ChangeRefusal> for SubmissionFailure {
    fn from(refusal: ChangeRefusal) -> Self {
        Self {
            reason: one_line(&refusal.0, FIXER_REASON_MAX_BYTES),
            last: false,
        }
    }
}

pub(crate) fn github_failure(failure: GitHubAppFailure) -> SubmissionFailure {
    match failure {
        GitHubAppFailure::Refused => {
            SubmissionFailure::last("GitHub refused the server's App access to this repository")
        }
        GitHubAppFailure::Unauthorized => {
            SubmissionFailure::last("GitHub does not accept the server's App")
        }
        GitHubAppFailure::TokenRejected => SubmissionFailure::last(
            "GitHub does not accept the access token stored for this repository's owner",
        ),
        GitHubAppFailure::TokenRefused => SubmissionFailure::last(
            "GitHub refused the stored access token: it lacks a permission for this repository",
        ),
        _ => SubmissionFailure::again("GitHub could not be asked; submit again in a moment"),
    }
}

/// One submission, ready to run outside the core lock.
pub struct ChangeSubmission {
    pub(crate) run_id: String,
    pub(crate) container: Arc<RunContainer>,
    /// The pooled checkout. Only its repository is read, never its files.
    pub(crate) checkout: PathBuf,
    pub(crate) state_directory: PathBuf,
    pub(crate) destination: ChangeDestination,
    pub(crate) protected_paths: Vec<String>,
    pub(crate) summary: String,
    pub(crate) team_agent_name: String,
    pub(crate) milestone_title: String,
    pub(crate) signed_in: SignedInAccounts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushedChange {
    pub commit: String,
    pub files: usize,
    /// New files and folders the repository ignores, which were left out.
    pub ignored: usize,
}

impl ChangeSubmission {
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Blocking: the container, Git, and GitHub. Never call it under the core
    /// lock. `may_push` is asked last, right before the push to the branch it
    /// is given.
    pub fn execute(
        &self,
        may_push: impl FnOnce(&str) -> bool,
    ) -> Result<PushedChange, SubmissionFailure> {
        self.destination.branch()?;
        let author = self
            .destination
            .host
            .author(&self.destination.repository)
            .map_err(github_failure)?;
        ChangeCommit {
            container: &self.container,
            checkout: &self.checkout,
            state_directory: &self.state_directory,
            protected_paths: &self.protected_paths,
            base: &self.destination.head,
            signed_in: &self.signed_in,
        }
        .make(
            &author,
            &commit_message(
                &self.summary,
                &self.team_agent_name,
                &self.milestone_title,
                self.container.unbuilt(),
            ),
            |repository, commit, pushed| self.push(repository, commit, pushed, may_push),
        )
    }

    fn push(
        &self,
        repository: &PreparedRepository<'_>,
        commit: &ObjectId,
        pushed: PushedChange,
        may_push: impl FnOnce(&str) -> bool,
    ) -> Result<PushedChange, SubmissionFailure> {
        // Everything above took a while: only what GitHub says now counts.
        let branch = self.destination.branch()?;
        let target = self
            .destination
            .host
            .push_target(&self.destination.repository, &branch)
            .map_err(github_failure)?;
        if !may_push(&branch) {
            return Err(SubmissionFailure::last(
                "This run ended, or an admin changed its agent or Project, before the push",
            ));
        }
        match repository.push(commit, &target) {
            Ok(PushOutcome::Pushed) => Ok(pushed),
            Ok(
                refused @ (PushOutcome::Unauthorized
                | PushOutcome::Rejected
                | PushOutcome::WorkflowsRefused),
            ) => Err(SubmissionFailure::last(push_refusal(
                &*self.destination.host,
                &self.destination.repository,
                refused,
            ))),
            // Whether an unanswered push arrived is only known by looking.
            Ok(PushOutcome::Moved) | Err(_) => match self.destination.host.pull_request(
                &self.destination.repository,
                self.destination.pull_request_number,
            ) {
                Ok(live) if live.head_commit == pushed.commit => Ok(pushed),
                Ok(live) if live.head_commit != self.destination.head => Err(moved()),
                Ok(_) => Err(SubmissionFailure::again(
                    "The push did not reach GitHub; submit again in a moment",
                )),
                Err(_) => Err(SubmissionFailure::last(
                    "The push got no answer, so it is not known whether the commit arrived",
                )),
            },
        }
    }
}

/// What a run changed, on its way into one commit.
pub(crate) struct ChangeCommit<'a> {
    pub(crate) container: &'a RunContainer,
    /// Only its repository is read, never its files.
    pub(crate) checkout: &'a Path,
    pub(crate) state_directory: &'a Path,
    pub(crate) protected_paths: &'a [String],
    /// The commit the run started from: the only parent.
    pub(crate) base: &'a str,
    pub(crate) signed_in: &'a SignedInAccounts,
}

impl ChangeCommit<'_> {
    /// Blocking. Reads the checked change out of the container, commits it in
    /// a private repository, and hands both to `push`, after which the
    /// repository is gone.
    pub(crate) fn make<T, E: From<SubmissionFailure>>(
        &self,
        author: &CommitIdentity,
        message: &str,
        push: impl FnOnce(&PreparedRepository<'_>, &ObjectId, PushedChange) -> Result<T, E>,
    ) -> Result<T, E> {
        let base = ObjectId::from_hex(self.base.as_bytes().to_vec()).map_err(git_failure)?;
        let runner = GitRunner::discover().map_err(git_failure)?;
        let facts = runner
            .inspect_repository(self.checkout)
            .map_err(git_failure)?;
        let folder = facts
            .worktree_root
            .as_deref()
            .and_then(|root| facts.resolved_path.strip_prefix(root).ok())
            .and_then(slash_path)
            .ok_or_else(|| {
                SubmissionFailure::last("The server could not find the Project in its checkout")
            })?;
        let private = PrivateFolder::create(self.state_directory).ok_or_else(|| {
            SubmissionFailure::last("The server could not make a private folder for the commit")
        })?;
        let repository = runner
            .prepare_repository(&private.0, &facts.common_dir, &base)
            .map_err(git_failure)?;
        let collected = {
            let files = self.container.changed_files().map_err(|refusal| {
                SubmissionFailure {
                    reason: refusal.to_string(),
                    last: refusal
                        != crate::runtime::playbook_evaluation::run_container::RunCommandRefusal::Busy,
                }
            })?;
            collect_changes(
                &files,
                &repository,
                &ChangeLimits {
                    folder: &folder,
                    protected_paths: self.protected_paths,
                },
            )
            .map_err(SubmissionFailure::from)?
        };
        if adds_private_address(&self.signed_in.addresses(), &repository, &collected.changes) {
            return Err(SubmissionFailure::again(PRIVATE_ADDRESS_REFUSED).into());
        }
        let commit = repository
            .make_commit(&collected.changes, author, message)
            .map_err(git_failure)?;
        push(
            &repository,
            &commit,
            PushedChange {
                commit: commit.as_hex().to_owned(),
                files: collected.changes.len(),
                ignored: collected.ignored,
            },
        )
    }
}

/// Whether a change holds a private address the commit did not hold there
/// already: whoever works on their own repository may be named in it.
fn adds_private_address(
    addresses: &PrivateAddresses,
    repository: &PreparedRepository<'_>,
    changes: &[PreparedChange],
) -> bool {
    changes.iter().any(|change| {
        let Some((_, content)) = &change.content else {
            return false;
        };
        let written = addresses.count_in(content);
        addresses.count_in(change.path.as_bytes()) > 0
            || (written > 0
                && repository
                    .base_file(&change.path)
                    .map_or(0, |before| addresses.count_in(&before))
                    < written)
    })
}

/// A folder of the daemon for one private repository, removed with the value.
pub(crate) struct PrivateFolder(PathBuf);

impl PrivateFolder {
    pub(crate) fn create(state_directory: &Path) -> Option<Self> {
        let parent = state_directory.join(CHECKOUTS_FOLDER);
        termloop_platform::ensure_private_directory(&parent).ok()?;
        let folder = parent.join(termloop_platform::generate_uuid_v4());
        if folder.symlink_metadata().is_ok() {
            return None;
        }
        termloop_platform::ensure_private_directory(&folder).ok()?;
        Some(Self(folder))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrivateFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Removes what a daemon that stopped in the middle left behind. Blocking.
pub fn sweep_fixer_commits(state_directory: &Path) {
    let parent = state_directory.join(CHECKOUTS_FOLDER);
    if parent
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_dir())
    {
        let _ = std::fs::remove_dir_all(parent);
    }
}

fn slash_path(path: &Path) -> Option<String> {
    path.components()
        .map(|part| match part {
            std::path::Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .map(|parts| parts.join("/"))
}

fn git_failure(error: GitError) -> SubmissionFailure {
    match error {
        GitError::CheckoutContentChanged => SubmissionFailure::again(
            "The commit did not contain exactly the submitted change, so it was not used",
        ),
        _ => SubmissionFailure::last("Git could not make the commit on the server"),
    }
}

/// The agent's own words, on one line and bounded; `None` when nothing is
/// left of them.
pub(crate) fn clean_summary(summary: &str) -> Option<String> {
    Some(one_line(summary, FIXER_SUMMARY_MAX_BYTES)).filter(|summary| !summary.is_empty())
}

/// `text` without line breaks, control, or invisible characters.
pub(crate) fn one_line(text: &str, max_bytes: usize) -> String {
    let mut line = String::new();
    for word in text
        .split(|character: char| character.is_whitespace() || character.is_control())
        .filter(|word| !word.is_empty())
    {
        let word = word
            .chars()
            .filter(|character| {
                !matches!(character,
                    '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e0fff}')
            })
            .collect::<String>();
        for character in std::iter::once(' ')
            .filter(|_| !line.is_empty() && !word.is_empty())
            .chain(word.chars())
            .collect::<Vec<_>>()
        {
            if line.len() + character.len_utf8() > max_bytes {
                return line.trim_end().to_owned();
            }
            line.push(character);
        }
    }
    line
}

/// Text that means nothing to Git, GitHub, or CI: no trailer, mention, issue
/// reference, or instruction to skip CI can come out of it.
pub(crate) fn inert(text: &str, max_chars: usize) -> String {
    one_line(text, FIXER_SUMMARY_MAX_BYTES)
        .chars()
        .filter(|character| !matches!(character, '#' | '@' | '*' | '`' | '<' | '>'))
        .map(|character| match character {
            '[' => '(',
            ']' => ')',
            other => other,
        })
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `prefix` and the agent's own words, or `fallback` when nothing is left of
/// them, above the daemon's trailers.
pub(crate) fn message_with_trailers(
    prefix: &str,
    summary: &str,
    fallback: &str,
    trailers: &[(&str, &str)],
) -> String {
    let subject = inert(summary, SUBJECT_MAX_CHARS);
    let subject = if subject.is_empty() {
        fallback
    } else {
        &subject
    };
    let trailers = trailers
        .iter()
        .map(|(name, value)| format!("{name}: {}\n", inert(value, TRAILER_MAX_CHARS)))
        .collect::<String>();
    format!("{prefix}{subject}\n\n{trailers}")
}

/// Says on the commit itself that nobody built it before the push.
pub(crate) fn unbuilt_trailer(
    unbuilt: Option<UnbuiltReason>,
) -> Option<(&'static str, &'static str)> {
    let said = match unbuilt? {
        UnbuiltReason::NotPrepared => "not built or tested before the push",
        UnbuiltReason::NothingToBuild => "nothing to build or test",
    };
    Some(("TermLoop-Checked", said))
}

fn commit_message(
    summary: &str,
    team_agent: &str,
    step: &str,
    unbuilt: Option<UnbuiltReason>,
) -> String {
    let mut trailers = vec![("TermLoop-Team-Agent", team_agent), ("TermLoop-Step", step)];
    trailers.extend(unbuilt_trailer(unbuilt));
    message_with_trailers("fix: ", summary, "address the review", &trailers)
}

#[cfg(test)]
pub(crate) mod tests;
