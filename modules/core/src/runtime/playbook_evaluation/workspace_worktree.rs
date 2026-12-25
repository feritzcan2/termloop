//! Evaluation workspaces as Git worktrees of the Project's repository, kept
//! under the daemon's own state directory:
//!
//! `<state>/teams-evaluation-worktrees/<project id>/termloop-evaluation-<n>`
//!
//! A worktree is created once and reused: each lease puts it at the requested
//! commit with a detached HEAD and removes everything else in it. The commit
//! is fetched from the Project repository's own remote, as the server's App or
//! with the owner's stored token where one of them acts and else with the OS
//! user's Git credential helpers, into refs private to the slot, so no branch
//! or remote-tracking ref of the Project moves.

use std::cell::OnceCell;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use termloop_gitio::{
    GitError, GitRefName, GitRunner, ObjectId, PrivateFetch, RemoteFact, RepositoryFacts,
    TreeFiles, WorkspaceCommit,
};
use termloop_providers::{
    GitHubAppConnection, GitHubAppFailure, GitHubRepository, parse_github_remote,
};

use super::environment_setup::files::{self, SourceSize};
use super::repository_rules;
use super::workspace::{
    EvaluationCommit, EvaluationWorkspace, EvaluationWorkspaceFailure as Failure,
    EvaluationWorkspaceProvider, EvaluationWorkspaceRequest,
};
use crate::github_app::git_access::{is_refused, read_credential};

/// The daemon-managed directory, under its state directory, that holds every
/// Project's evaluation worktrees.
pub const EVALUATION_WORKTREES_DIRECTORY: &str = "teams-evaluation-worktrees";
/// All of one preparation. The step's claim lasts ten minutes, and the
/// evaluator needs most of them.
const PREPARATION_DEADLINE: Duration = Duration::from_secs(4 * 60);
const REMOTE_READ_DEADLINE: Duration = Duration::from_millis(2_500);

const GIT_SUFFIX: &str = "-git";

/// What a place of the pool, counted from zero, is called in its Project's
/// directory.
pub(crate) fn slot_name(slot: usize) -> String {
    format!("termloop-evaluation-{}", slot + 1)
}

/// Where the small repository for a container's copy of that place is.
pub(crate) fn git_name(slot: usize) -> String {
    slot_name(slot) + GIT_SUFFIX
}

pub struct EvaluationWorktrees {
    root: PathBuf,
    github: Option<GitHubAppConnection>,
    /// Two readers of one Project share a private ref.
    reading: Mutex<()>,
}

impl EvaluationWorktrees {
    pub fn new(state_directory: &Path) -> Self {
        Self {
            root: state_directory.join(EVALUATION_WORKTREES_DIRECTORY),
            github: None,
            reading: Mutex::default(),
        }
    }

    /// Fetches as `github` where its App or a stored token acts.
    pub fn with_github(mut self, github: Option<GitHubAppConnection>) -> Self {
        self.github = github;
        self
    }

    /// The slot's directory, whose parents exist and are the pool's own real
    /// directories. The slot itself may not exist yet.
    fn slot_directory(&self, project_id: &str, slot: usize) -> Result<PathBuf, Failure> {
        // A Project id is generated, but it becomes a path here: exactly one
        // plain component, or nothing is touched.
        let mut components = Path::new(project_id).components();
        if !matches!(
            (components.next(), components.next()),
            (Some(Component::Normal(name)), None) if name == project_id
        ) {
            return Err(Failure::StorageFailed);
        }
        let storage = |_| Failure::StorageFailed;
        // Refuses a link in place of either directory.
        termloop_platform::ensure_private_directory(&self.root).map_err(storage)?;
        let project = self.root.join(project_id);
        termloop_platform::ensure_private_directory(&project).map_err(storage)?;
        let root =
            termloop_platform::canonical_existing_directory_path(&self.root).map_err(storage)?;
        let project =
            termloop_platform::canonical_existing_directory_path(&project).map_err(storage)?;
        if project.parent() != Some(root.as_path()) {
            return Err(Failure::StorageFailed);
        }
        Ok(project.join(slot_name(slot)))
    }
}

impl EvaluationWorkspaceProvider for EvaluationWorktrees {
    fn prepare(
        &self,
        request: &EvaluationWorkspaceRequest,
    ) -> Result<EvaluationWorkspace, Failure> {
        let runner = GitRunner::discover()
            .and_then(|runner| runner.with_absolute_timeout(PREPARATION_DEADLINE))
            .map_err(failure)?;
        let repository = runner
            .inspect_repository(&request.project_folder)
            .map_err(|error| match failure(error) {
                Failure::Failed | Failure::StorageFailed => Failure::RepositoryUnavailable,
                other => other,
            })?;
        let slot = self.slot_directory(&request.project_id, request.slot)?;
        let source = CommitSource {
            runner: &runner,
            repository: &repository.resolved_path,
            remote: select_remote(&runner, &repository, request.repository.as_deref())?,
            github: self.github.as_ref(),
            fetching: OnceCell::new(),
            ref_prefix: format!(
                "refs/termloop/evaluation/{}/{}",
                request.project_id,
                request.slot + 1
            ),
        };
        let Resolved {
            commit,
            base,
            compared_base,
            rules,
        } = source.resolve(request)?;
        place(&runner, &repository, &slot, &commit)?;
        // A Project may be a folder inside its repository.
        let inside = repository
            .worktree_root
            .as_deref()
            .and_then(|root| repository.resolved_path.strip_prefix(root).ok())
            .filter(|relative| !relative.as_os_str().is_empty())
            .map(|relative| slot.join(relative))
            .filter(|directory| {
                termloop_platform::canonical_directory_if_exists(directory)
                    .ok()
                    .flatten()
                    .as_ref()
                    == Some(directory)
            });
        Ok(EvaluationWorkspace {
            directory: inside
                .unwrap_or(slot)
                .to_str()
                .ok_or(Failure::StorageFailed)?
                .to_owned(),
            commit: commit.as_hex().to_owned(),
            base_commit: base.map(|base| base.as_hex().to_owned()),
            compared_base_commit: compared_base.map(|base| base.as_hex().to_owned()),
            rules_commit: rules.map(|commit| commit.as_hex().to_owned()),
        })
    }

    fn git_for_a_copy(
        &self,
        request: &EvaluationWorkspaceRequest,
        workspace: &EvaluationWorkspace,
    ) -> Option<PathBuf> {
        let slot = self
            .slot_directory(&request.project_id, request.slot)
            .ok()?;
        write_git_for_a_copy(&slot, request, workspace)
    }

    fn repository_rules(
        &self,
        project_folder: &Path,
        workspace: &EvaluationWorkspace,
    ) -> termloop_invocation::RepositoryRules {
        repository_rules::read(project_folder, workspace)
    }

    fn github_repository(&self, project_folder: &Path) -> Option<String> {
        crate::companion_integrations::repository_pull_requests::observe_project_github_repository(
            project_folder,
        )
        .ok()
        .map(|repository| format!("{}/{}", repository.owner, repository.name))
    }

    fn source_size(&self, project_folder: &Path, commit: &str) -> Option<SourceSize> {
        let runner = GitRunner::discover()
            .and_then(|runner| runner.with_absolute_timeout(PREPARATION_DEADLINE))
            .ok()?;
        let repository = runner.inspect_repository(project_folder).ok()?;
        let commit = ObjectId::from_hex(commit.as_bytes().to_vec()).ok()?;
        let mut size = SourceSize::default();
        runner
            .visit_tree(&repository.resolved_path, &commit, |path, bytes| {
                size.add(path, bytes);
            })
            .ok()?;
        Some(size)
    }

    fn read_branch(
        &self,
        project_id: &str,
        project_folder: &Path,
        branch: &str,
    ) -> Result<(String, TreeFiles), Failure> {
        let runner = GitRunner::discover()
            .and_then(|runner| runner.with_absolute_timeout(PREPARATION_DEADLINE))
            .map_err(failure)?;
        let repository = runner
            .inspect_repository(project_folder)
            .map_err(|_| Failure::RepositoryUnavailable)?;
        let source = CommitSource {
            runner: &runner,
            repository: &repository.resolved_path,
            remote: select_remote(&runner, &repository, None)?,
            github: self.github.as_ref(),
            fetching: OnceCell::new(),
            ref_prefix: format!("refs/termloop/evaluation/{project_id}/setup"),
        };
        let target = source.private_ref("commit")?;
        let fetch = PrivateFetch::branch(branch, target.clone()).map_err(failure)?;
        let _reading = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
        let commit = source.available(None, Some(fetch), &target)?;
        let mut left_out = false;
        let mut found = runner
            .tree_files(
                &repository.resolved_path,
                &commit,
                files::FILE_LIMITS,
                |name| {
                    left_out |= files::is_left_out(name);
                    files::enters(name)
                },
                files::wants,
            )
            .map_err(failure)?;
        found.truncated |= left_out;
        Ok((commit.as_hex().to_owned(), found))
    }
}

/// Beside the slot, whose lease it lasts as long as. The next one writes its
/// own: branch, date, and files may all differ.
fn write_git_for_a_copy(
    slot: &Path,
    request: &EvaluationWorkspaceRequest,
    workspace: &EvaluationWorkspace,
) -> Option<PathBuf> {
    let place = slot.with_file_name(format!("{}{GIT_SUFFIX}", slot.file_name()?.to_str()?));
    termloop_platform::ensure_private_directory(&place).ok()?;
    for earlier in std::fs::read_dir(&place).ok()? {
        let earlier = earlier.ok()?;
        if earlier.file_type().ok()?.is_dir() {
            std::fs::remove_dir_all(earlier.path()).ok()?;
        } else {
            std::fs::remove_file(earlier.path()).ok()?;
        }
    }
    // Docker Desktop goes on missing what is in a folder that was removed and
    // made again under the same name, so each run's has a name of its own.
    let place = place.join(termloop_platform::current_epoch_ms().to_string());
    let folder = Path::new(&workspace.directory)
        .strip_prefix(slot)
        .ok()?
        .components()
        .map(|part| part.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()?
        .join("/");
    let commit = ObjectId::from_hex(workspace.commit.as_bytes().to_vec()).ok()?;
    let runner = GitRunner::discover().ok()?;
    let repository = runner.inspect_repository(slot).ok()?;
    std::fs::create_dir(&place).ok()?;
    let written = runner.write_workspace_repository(
        &place,
        &repository.common_dir,
        WorkspaceCommit {
            commit: &commit,
            folder: &folder,
            branch: request.branch(),
        },
    );
    if written.is_err() {
        let _ = std::fs::remove_dir_all(&place);
    }
    written.ok()
}

/// Puts the slot at `commit`, reusing the worktree already there. One that
/// cannot be reset (another repository's, damaged, or interrupted) is removed
/// and created again; nothing in the pool is worth keeping.
fn place(
    runner: &GitRunner,
    repository: &RepositoryFacts,
    slot: &Path,
    commit: &ObjectId,
) -> Result<(), Failure> {
    let present = match slot.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => true,
        // Only a real directory is ever ours to clean or remove.
        Ok(_) => return Err(Failure::StorageFailed),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return Err(Failure::StorageFailed),
    };
    let reused = present
        && match runner.reset_detached_worktree(slot, &repository.common_dir, commit) {
            Ok(()) => true,
            Err(error @ GitError::Timeout { .. }) => return Err(failure(error)),
            Err(_) => false,
        };
    if !reused {
        if present {
            // `slot` is a real directory directly under the pool's own
            // canonical directory, proven above and by `slot_directory`.
            std::fs::remove_dir_all(slot).map_err(|_| Failure::StorageFailed)?;
        }
        runner
            .add_detached_worktree(&repository.resolved_path, slot, commit)
            .map_err(failure)?;
    }
    if runner.is_detached_at(slot, commit).map_err(failure)? {
        Ok(())
    } else {
        Err(Failure::Failed)
    }
}

/// The remote that is the pull request's repository, `origin` first; `origin`
/// when none says so (a renamed repository, or an SSH host alias).
fn select_remote(
    runner: &GitRunner,
    repository: &RepositoryFacts,
    pull_request_repository: Option<&str>,
) -> Result<RemoteFact, Failure> {
    let mut remotes = runner
        .observe_remotes_with_timeout(&repository.resolved_path, REMOTE_READ_DEADLINE)
        .map_err(failure)?;
    remotes.sort_by_key(|remote| remote.name != b"origin");
    let wanted = pull_request_repository.and_then(GitHubRepository::from_slug);
    let names_it = |remote: &&RemoteFact| {
        wanted.as_ref().is_some_and(|wanted| {
            remote
                .fetch_urls
                .iter()
                .any(|url| parse_github_remote(url).is_ok_and(|found| found.same_as(wanted)))
        })
    };
    remotes
        .iter()
        .find(names_it)
        .or_else(|| remotes.iter().find(|remote| remote.name == b"origin"))
        .cloned()
        .ok_or(Failure::RemoteUnavailable)
}

struct CommitSource<'a> {
    runner: &'a GitRunner,
    repository: &'a Path,
    remote: RemoteFact,
    ref_prefix: String,
    github: Option<&'a GitHubAppConnection>,
    fetching: OnceCell<Result<GitRunner, Failure>>,
}

struct Resolved {
    commit: ObjectId,
    base: Option<ObjectId>,
    compared_base: Option<ObjectId>,
    /// Where the repository's own rules are read.
    rules: Option<ObjectId>,
}

/// What the tracked branches say about where a pull request starts.
#[derive(Default)]
struct ChangeStart {
    base: Option<ObjectId>,
    /// A commit of the target branch that does not hold the change: its
    /// newest, or the one the change starts from. Whatever only the pull
    /// request has must never get here, so what GitHub names as its base does
    /// not: its author chooses that branch.
    rules: Option<ObjectId>,
}

impl CommitSource<'_> {
    /// The runner that may read the remote, asked for only when something has
    /// to be fetched.
    fn fetching(&self) -> Result<&GitRunner, Failure> {
        self.fetching
            .get_or_init(|| {
                let repository = self
                    .remote
                    .fetch_urls
                    .iter()
                    .find_map(|url| parse_github_remote(url).ok());
                let credential = match &repository {
                    Some(repository) => {
                        read_credential(self.github, repository).map_err(credential_failure)?
                    }
                    None => None,
                };
                Ok(self.runner.clone().with_read_credential(credential))
            })
            .as_ref()
            .map_err(|failure| *failure)
    }

    fn fetch(
        &self,
        fetch: impl FnOnce(&GitRunner) -> Result<(), GitError>,
    ) -> Result<Result<(), GitError>, Failure> {
        let runner = self.fetching()?;
        match fetch(runner) {
            Err(error) if is_refused(runner, &error) => Err(Failure::AccessRefused),
            fetched => Ok(fetched),
        }
    }

    /// The commit to judge, held locally, and the commit it is compared with.
    fn resolve(&self, request: &EvaluationWorkspaceRequest) -> Result<Resolved, Failure> {
        let target = self.private_ref("commit")?;
        match &request.commit {
            EvaluationCommit::PullRequestHead { head } => {
                let fetch = request
                    .pull_request_number
                    .map(|number| PrivateFetch::pull_request_head(number, target.clone()))
                    .transpose()
                    .map_err(failure)?;
                let commit = self.available(head.as_deref(), fetch, &target)?;
                let start = self.pull_request_start(
                    &request.tracked_branches,
                    request.target_branch.as_deref(),
                    request.merged_as.as_deref(),
                    &commit,
                );
                Ok(Resolved {
                    commit,
                    base: start.base,
                    compared_base: None,
                    rules: start.rules,
                })
            }
            // Both changes are held here, so the agent can read each of them
            // without asking the host.
            EvaluationCommit::Comparison {
                pair,
                second_merged_as,
            } => {
                let first = self.pull_request_head(
                    pair.first_number,
                    &pair.first_head_oid,
                    &self.private_ref("compared")?,
                )?;
                let compared_base = self
                    .pull_request_start(
                        &request.tracked_branches,
                        None,
                        request.merged_as.as_deref(),
                        &first,
                    )
                    .base
                    .or_else(|| self.known_base(request, pair.first_number, &first));
                let commit =
                    self.pull_request_head(pair.second_number, &pair.second_head_oid, &target)?;
                let start = self.pull_request_start(
                    std::slice::from_ref(&pair.target_branch),
                    Some(&pair.target_branch),
                    second_merged_as.as_deref(),
                    &commit,
                );
                let base = start
                    .base
                    .or_else(|| self.known_base(request, pair.second_number, &commit));
                Ok(Resolved {
                    commit,
                    base,
                    compared_base,
                    rules: start.rules,
                })
            }
            EvaluationCommit::Landed {
                branch,
                commit,
                change,
            } => {
                let fetch = PrivateFetch::branch(branch, target.clone()).map_err(failure)?;
                let landed = self.available(commit.as_deref(), Some(fetch), &target)?;
                // A branch tip says nothing about where the change begins.
                let base = commit.as_ref().and_then(|_| {
                    self.runner
                        .first_parent(self.repository, &landed)
                        .ok()
                        .flatten()
                });
                // Nor does a branch head whose last step was not the change.
                let base = base.filter(|base| {
                    change.as_deref().is_none_or(|change| {
                        self.runner
                            .commit_contains(self.repository, base.as_hex(), change)
                            .is_ok_and(|contained| contained == Some(false))
                    })
                });
                Ok(Resolved {
                    rules: Some(landed.clone()),
                    commit: landed,
                    base,
                    compared_base: None,
                })
            }
        }
    }

    fn pull_request_head(
        &self,
        number: u64,
        head: &str,
        target: &GitRefName,
    ) -> Result<ObjectId, Failure> {
        let fetch = PrivateFetch::pull_request_head(number, target.clone()).map_err(failure)?;
        self.available(Some(head), Some(fetch), target)
    }

    /// `wanted`, from the repository, else from `fetch`, else by its own id
    /// (a force-pushed head is on no ref any more). Without a `wanted`, what
    /// `fetch` brings.
    fn available(
        &self,
        wanted: Option<&str>,
        fetch: Option<PrivateFetch>,
        target: &GitRefName,
    ) -> Result<ObjectId, Failure> {
        let wanted = wanted
            .map(|oid| ObjectId::from_hex(oid.as_bytes().to_vec()))
            .transpose()
            .map_err(failure)?;
        let held = |oid: &ObjectId| {
            self.runner
                .commit_exists(self.repository, oid)
                .map_err(failure)
        };
        if let Some(wanted) = &wanted
            && held(wanted)?
        {
            return Ok(wanted.clone());
        }
        let fetched = match fetch {
            Some(fetch) => self.fetch(|runner| {
                runner.fetch_private_refs(self.repository, &self.remote.name, &[fetch])
            })?,
            None => Err(GitError::RemoteRefMissing),
        };
        let Some(wanted) = wanted else {
            fetched.map_err(failure)?;
            return self
                .runner
                .resolve_ref(self.repository, target)
                .map_err(failure)?
                .ok_or(Failure::CommitMissing);
        };
        match fetched {
            Ok(()) if held(&wanted)? => return Ok(wanted),
            Ok(()) | Err(GitError::RemoteRefMissing) => {}
            Err(error) => return Err(failure(error)),
        }
        match self.fetch(|runner| {
            runner.fetch_private_commit(self.repository, &self.remote.name, &wanted, target)
        })? {
            Ok(()) if held(&wanted)? => Ok(wanted),
            // The remote was reachable a moment ago; it refuses this commit.
            Ok(()) | Err(GitError::RemoteUnavailable) => Err(Failure::CommitMissing),
            Err(error) => Err(failure(error)),
        }
    }

    /// Where the pull request's change starts. Best effort, from branches
    /// fetched just now: a stale one would show other people's changes as
    /// part of this one, so after a failed fetch it stays unknown.
    fn pull_request_start(
        &self,
        tracked_branches: &[String],
        target_branch: Option<&str>,
        merged_as: Option<&str>,
        head: &ObjectId,
    ) -> ChangeStart {
        let destinations = tracked_branches
            .iter()
            .enumerate()
            .filter_map(|(index, branch)| {
                let destination = self.private_ref(&format!("branch-{index}")).ok()?;
                let fetch = PrivateFetch::branch(branch, destination.clone()).ok()?;
                Some((fetch, destination, branch.as_str()))
            })
            .collect::<Vec<_>>();
        if destinations.is_empty() {
            return ChangeStart::default();
        }
        let fetches = destinations
            .iter()
            .map(|(fetch, ..)| fetch.clone())
            .collect::<Vec<_>>();
        let fetch = |fetches: &[PrivateFetch]| {
            self.fetch(|runner| {
                runner.fetch_private_refs(self.repository, &self.remote.name, fetches)
            })
            .unwrap_or(Err(GitError::RemoteUnavailable))
        };
        let fetched = match fetch(&fetches) {
            Ok(()) => destinations,
            // One tracked branch does not exist; use the others.
            Err(GitError::RemoteRefMissing) => destinations
                .into_iter()
                .filter(|(one, ..)| fetch(std::slice::from_ref(one)).is_ok())
                .collect(),
            Err(_) => return ChangeStart::default(),
        };
        // Once merged, the branch holds the change itself; compare with the
        // branch as it was right before.
        let merged = merged_as
            .and_then(|oid| ObjectId::from_hex(oid.as_bytes().to_vec()).ok())
            .and_then(|oid| self.runner.first_parent(self.repository, &oid).ok()?);
        let tips = fetched
            .iter()
            .filter_map(|(_, reference, branch)| {
                let tip = self.runner.resolve_ref(self.repository, reference).ok()??;
                Some((*branch, tip))
            })
            .collect::<Vec<_>>();
        let branches = match merged {
            Some(before) => vec![before],
            None => tips.iter().map(|(_, tip)| tip.clone()).collect(),
        };
        let base = self
            .runner
            .nearest_merge_base(self.repository, head, &branches)
            .ok()
            .flatten()
            .filter(|base| base != head);
        let lacks = |commit: &str, contained: &str| {
            self.runner
                .commit_contains(self.repository, commit, contained)
                .is_ok_and(|contains| contains == Some(false))
        };
        let rules = match merged_as {
            // The branch holds the change now. A change that landed as its own
            // commits also has the one before its last in it.
            Some(merged_as) => base.clone().filter(|_| lacks(head.as_hex(), merged_as)),
            None => {
                let target = match (target_branch, tracked_branches) {
                    (Some(target), _) => tips.iter().find(|(branch, _)| *branch == target),
                    (None, [_]) => tips.first(),
                    (None, _) => None,
                };
                target
                    .map(|(_, tip)| tip.clone())
                    .filter(|tip| lacks(tip.as_hex(), head.as_hex()))
                    .or_else(|| base.clone())
            }
        };
        ChangeStart { base, rules }
    }

    /// The same from the commit GitHub names for the pull request, for a
    /// change that goes to a branch nobody tracks or that is gone.
    fn known_base(
        &self,
        request: &EvaluationWorkspaceRequest,
        number: u64,
        head: &ObjectId,
    ) -> Option<ObjectId> {
        let (_, known) = request.known_bases.iter().find(|(of, _)| *of == number)?;
        let target = self.private_ref("known-base").ok()?;
        let known = self.available(Some(known), None, &target).ok()?;
        self.runner
            .nearest_merge_base(self.repository, head, &[known])
            .ok()?
            .filter(|base| base != head)
    }

    fn private_ref(&self, name: &str) -> Result<GitRefName, Failure> {
        GitRefName::from_bytes(format!("{}/{name}", self.ref_prefix).into_bytes()).map_err(failure)
    }
}

fn credential_failure(failure: GitHubAppFailure) -> Failure {
    match failure {
        GitHubAppFailure::Unauthorized
        | GitHubAppFailure::Refused
        | GitHubAppFailure::TokenRejected
        | GitHubAppFailure::TokenRefused => Failure::AccessRefused,
        GitHubAppFailure::Timeout => Failure::TimedOut,
        _ => Failure::RemoteUnavailable,
    }
}

fn failure(error: GitError) -> Failure {
    match error {
        GitError::NotRepository => Failure::RepositoryUnavailable,
        GitError::GitUnavailable | GitError::UnsupportedVersion { .. } => Failure::GitUnavailable,
        GitError::RemoteUnavailable | GitError::RemoteRepositoryNotFound => {
            Failure::RemoteUnavailable
        }
        GitError::RemoteRefMissing => Failure::CommitMissing,
        GitError::Timeout { .. } => Failure::TimedOut,
        GitError::PermissionDenied { .. } | GitError::PathConflict => Failure::StorageFailed,
        _ => Failure::Failed,
    }
}

#[cfg(test)]
pub(crate) mod tests;
