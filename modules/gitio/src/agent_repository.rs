//! The repository an agent works with that acts on GitHub but has no shell.
//!
//! It is private to one run: its own configuration, refs, and index in a
//! folder of the daemon, with the Project repository's objects borrowed and
//! only read, and a checkout somebody else lends as its work tree. So nothing
//! the agent does reaches the Project's refs, and removing the folder forgets
//! all of it. The agent gives only commands [`AgentGitCommand`] allows; it
//! never talks to a remote. Symlinks are checked out as plain files, so no
//! path in the checkout leads out of it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use termloop_platform::{CommandOutcome, CommandTermination, SecureSecret};

use crate::error::{command_failure, contains, is_permission_denied};
use crate::mutation::{FETCH_GIT_DEADLINE, is_remote_unavailable};
use crate::prepared_commit::{IO, LOCAL_DEADLINE, PARSE};
use crate::private_git::{PrivateGit, REMOVED_VARIABLES};
use crate::remote_credential::github_location;
use crate::repository::parse_oid;
use crate::{
    CommitIdentity, GitError, GitOperation, GitRefName, GitRunner, ObjectId, PushOutcome,
    PushTarget,
};

mod command;

pub use command::AgentGitCommand;

/// Checking out a large tree takes far longer than any other command.
const CHECKOUT_DEADLINE: Duration = Duration::from_secs(3 * 60);
/// What an agent reads of one command.
const OUTPUT_MAX_BYTES: usize = 48 * 1024;

/// Where the followed branches are read from.
pub struct FetchSource {
    location: OsString,
    allowed_protocol: &'static str,
    /// The whole `Authorization` header value.
    authorization: Option<SecureSecret>,
}

impl std::fmt::Debug for FetchSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FetchSource(<redacted>)")
    }
}

impl FetchSource {
    pub fn github(
        owner: &str,
        repository: &str,
        authorization: SecureSecret,
    ) -> Result<Self, GitError> {
        let header = std::str::from_utf8(authorization.expose()).unwrap_or_default();
        if header.is_empty() || header.bytes().any(|byte| byte.is_ascii_control()) {
            return Err(GitError::ParseFailed {
                operation: GitOperation::Fetch,
            });
        }
        Ok(Self {
            location: github_location(owner, repository, GitOperation::Fetch)?.into(),
            allowed_protocol: "https",
            authorization: Some(authorization),
        })
    }

    /// A local bare repository standing in for the remote.
    #[cfg(any(test, feature = "test-support"))]
    pub fn local_for_tests(path: &Path) -> Self {
        Self {
            location: termloop_platform::subprocess_path_argument(path).into_os_string(),
            allowed_protocol: "file",
            authorization: None,
        }
    }
}

/// What one command printed, for the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentGitOutput {
    pub exit_code: i32,
    pub output: String,
    pub truncated: bool,
}

/// What the agent's current branch adds to the followed ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentBranch {
    pub head: ObjectId,
    /// Newest first, and one more than asked for when there are too many.
    pub commits: Vec<ObjectId>,
    /// A cherry-pick is not finished.
    pub picking: bool,
}

/// How GitHub brought a pull request into its branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandingMethod {
    Merge,
    Squash,
    Rebase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandedCommits {
    pub method: LandingMethod,
    /// The merge or squash commit, or every rebased one, the oldest first.
    pub commits: Vec<ObjectId>,
}

pub struct AgentRepository {
    runner: GitRunner,
    git_dir: PathBuf,
    home: PathBuf,
    /// The root of the lent checkout.
    work_tree: PathBuf,
    identity: CommitIdentity,
}

impl GitRunner {
    /// Creates the repository in `directory`, an empty private folder, for
    /// the checkout at `work_tree`, whose files it takes over. The objects are
    /// borrowed from the repository at `source_common_dir`. `like` is any
    /// commit of it.
    pub fn agent_repository(
        &self,
        directory: &Path,
        source_common_dir: &Path,
        work_tree: &Path,
        like: &ObjectId,
        identity: CommitIdentity,
    ) -> Result<AgentRepository, GitError> {
        let repository = AgentRepository {
            runner: self.clone().without_absolute_deadline(),
            git_dir: directory.join("repository.git"),
            home: directory.join("home"),
            work_tree: work_tree.to_owned(),
            identity,
        };
        for folder in [&repository.git_dir, &repository.home] {
            if folder.symlink_metadata().is_ok() {
                return Err(GitError::PathConflict);
            }
            termloop_platform::ensure_private_directory(folder).map_err(|_| IO)?;
        }
        let private = repository.private();
        private.create(like)?;
        private.borrow_objects(source_common_dir)?;
        Ok(repository)
    }
}

/// The name `origin/<branch>` of a followed branch, as the agent uses it.
fn followed_ref(branch: &str) -> String {
    format!("refs/remotes/origin/{branch}")
}

fn pull_request_ref(number: u64) -> String {
    format!("refs/remotes/pull/{number}")
}

impl AgentRepository {
    pub fn work_tree(&self) -> &Path {
        &self.work_tree
    }

    /// Reads `branches`, and the heads of `pull_requests`, as they are now.
    /// Returns the branches that exist.
    pub fn fetch(
        &self,
        source: &FetchSource,
        branches: &[String],
        pull_requests: &[u64],
    ) -> Result<Vec<String>, GitError> {
        let refspec = |from: String, to: String| -> Result<String, GitError> {
            GitRefName::from_bytes(from.clone().into_bytes())?;
            GitRefName::from_bytes(to.clone().into_bytes())?;
            Ok(format!("+{from}:{to}"))
        };
        let mut wanted = branches
            .iter()
            .map(|branch| {
                refspec(format!("refs/heads/{branch}"), followed_ref(branch))
                    .map(|refspec| (Some(branch), refspec))
            })
            .collect::<Result<Vec<_>, _>>()?;
        for number in pull_requests.iter().copied() {
            wanted.push((
                None,
                refspec(format!("refs/pull/{number}/head"), pull_request_ref(number))?,
            ));
        }
        let all = wanted
            .iter()
            .map(|(_, refspec)| refspec.clone())
            .collect::<Vec<_>>();
        let found = match self.fetch_refs(source, all) {
            Ok(()) => wanted,
            // One of them is gone; the others still count.
            Err(GitError::RemoteRefMissing) => {
                let mut found = Vec::new();
                for one in wanted {
                    match self.fetch_refs(source, vec![one.1.clone()]) {
                        Ok(()) => found.push(one),
                        Err(GitError::RemoteRefMissing) => {}
                        Err(error) => return Err(error),
                    }
                }
                found
            }
            Err(error) => return Err(error),
        };
        Ok(found
            .into_iter()
            .filter_map(|(branch, _)| branch.cloned())
            .collect())
    }

    fn fetch_refs(&self, source: &FetchSource, refspecs: Vec<String>) -> Result<(), GitError> {
        let mut args = [
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
            "--",
        ]
        .map(OsString::from)
        .to_vec();
        args.push(source.location.clone());
        args.extend(refspecs.into_iter().map(OsString::from));
        let outcome = self.private().execute(
            GitOperation::Fetch,
            &self.home,
            args,
            PrivateGit::with_authorization(source.authorization.as_ref())?,
            vec![("GIT_ALLOW_PROTOCOL".into(), source.allowed_protocol.into())],
            None,
            FETCH_GIT_DEADLINE,
        )?;
        if outcome.success() {
            return Ok(());
        }
        let stderr = &outcome.stderr;
        if contains(stderr, b"couldn't find remote ref") {
            return Err(GitError::RemoteRefMissing);
        }
        if is_remote_unavailable(stderr) {
            return Err(GitError::RemoteUnavailable);
        }
        Err(failure(GitOperation::Fetch, &outcome))
    }

    /// Puts the checkout at `commit` on no branch, with nothing else in it.
    pub fn start_at(&self, commit: &ObjectId) -> Result<(), GitError> {
        self.checked(
            GitOperation::ResetWorktree,
            &[
                "checkout",
                "--quiet",
                "--force",
                "--detach",
                commit.as_hex(),
            ],
            CHECKOUT_DEADLINE,
        )?;
        self.checked(
            GitOperation::ResetWorktree,
            &["clean", "--quiet", "-ffdx"],
            CHECKOUT_DEADLINE,
        )
        .map(|_| ())
    }

    pub fn followed_tip(&self, branch: &str) -> Result<Option<ObjectId>, GitError> {
        self.resolve(&followed_ref(branch))
    }

    pub fn pull_request_head(&self, number: u64) -> Result<Option<ObjectId>, GitError> {
        self.resolve(&pull_request_ref(number))
    }

    /// Runs a checked command in the checkout. An exit code that is not zero
    /// is an answer, for example a conflict.
    pub fn run(&self, arguments: &[String]) -> Result<AgentGitOutput, GitError> {
        let mut args = vec![OsString::from("--no-pager")];
        args.extend(arguments.iter().map(OsString::from));
        let outcome = self.execute(GitOperation::Status, args, true, LOCAL_DEADLINE)?;
        let CommandTermination::Exited { code } = outcome.termination else {
            return Err(match outcome.termination {
                CommandTermination::TimedOut => GitError::Timeout {
                    operation: GitOperation::Status,
                },
                _ => failure(GitOperation::Status, &outcome),
            });
        };
        let mut output = String::from_utf8_lossy(&outcome.stdout).into_owned();
        if !outcome.stderr.is_empty() {
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(&String::from_utf8_lossy(&outcome.stderr));
        }
        for (path, name) in [
            (&self.work_tree, "."),
            (&self.git_dir, ".git"),
            (&self.home, "~"),
        ] {
            if let Some(path) = path.to_str() {
                output = output.replace(path, name);
            }
        }
        let truncated =
            outcome.stdout_truncated || outcome.stderr_truncated || output.len() > OUTPUT_MAX_BYTES;
        if output.len() > OUTPUT_MAX_BYTES {
            let end = (0..=OUTPUT_MAX_BYTES)
                .rev()
                .find(|end| output.is_char_boundary(*end))
                .unwrap_or(0);
            output.truncate(end);
        }
        Ok(AgentGitOutput {
            exit_code: code,
            output,
            truncated,
        })
    }

    /// What the current commit adds to every followed branch, at most `max`
    /// commits and one more.
    pub fn branch(&self, max: usize) -> Result<AgentBranch, GitError> {
        let head = self.resolve("HEAD")?.ok_or(GitError::RemoteRefMissing)?;
        let limit = format!("--max-count={}", max + 1);
        let commits = self.oids(&[
            "rev-list",
            &limit,
            head.as_hex(),
            "--not",
            "--remotes=origin",
        ])?;
        Ok(AgentBranch {
            head,
            commits,
            picking: self.git_dir.join("CHERRY_PICK_HEAD").exists()
                || self.git_dir.join("sequencer").exists(),
        })
    }

    /// The paths whose content in `commit` is in none of `known`, deleted
    /// ones included. One of `known` that is not there says nothing.
    pub fn paths_unlike(
        &self,
        commit: &ObjectId,
        known: &[ObjectId],
    ) -> Result<Vec<String>, GitError> {
        let mut unlike: Option<Vec<Vec<u8>>> = None;
        let mut failed = None;
        for other in known {
            let outcome = self.checked(
                GitOperation::CommitChanges,
                &[
                    "diff-tree",
                    "-r",
                    "-z",
                    "--name-only",
                    "--no-renames",
                    other.as_hex(),
                    commit.as_hex(),
                ],
                LOCAL_DEADLINE,
            );
            let outcome = match outcome {
                Ok(outcome) => outcome,
                Err(error) => {
                    failed = Some(error);
                    continue;
                }
            };
            let paths = outcome
                .stdout
                .split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
                .map(<[u8]>::to_vec)
                .collect::<Vec<_>>();
            unlike = Some(match unlike {
                None => paths,
                Some(before) => {
                    let paths = paths.into_iter().collect::<std::collections::HashSet<_>>();
                    before
                        .into_iter()
                        .filter(|path| paths.contains(path))
                        .collect()
                }
            });
        }
        unlike
            .ok_or_else(|| failed.unwrap_or(GitError::RemoteRefMissing))?
            .into_iter()
            .map(|path| String::from_utf8(path).map_err(|_| PARSE))
            .collect()
    }

    /// How the pull request with this head became `landed`, and as which
    /// commits; `None` when that cannot be told.
    pub fn landing(
        &self,
        landed: &ObjectId,
        head: &ObjectId,
    ) -> Result<Option<LandedCommits>, GitError> {
        let parents = self.parents(landed)?;
        let method = match parents.as_slice() {
            [_, _] => LandingMethod::Merge,
            [before] => {
                // The commits of the pull request against those that landed.
                let bases = self.oids(&["merge-base", before.as_hex(), head.as_hex()])?;
                let Some(base) = bases.first() else {
                    return Ok(None);
                };
                let own = self.signatures(&format!("{}..{}", base.as_hex(), head.as_hex()))?;
                if own.len() > 1 {
                    let count = format!("--max-count={}", own.len());
                    let last =
                        self.oids(&["rev-list", &count, "--first-parent", landed.as_hex()])?;
                    let landed_as = last
                        .iter()
                        .map(|commit| self.signature(commit))
                        .collect::<Result<Vec<_>, _>>()?;
                    if landed_as == own {
                        return Ok(Some(LandedCommits {
                            method: LandingMethod::Rebase,
                            commits: last.into_iter().rev().collect(),
                        }));
                    }
                }
                LandingMethod::Squash
            }
            _ => return Ok(None),
        };
        Ok(Some(LandedCommits {
            method,
            commits: vec![landed.clone()],
        }))
    }

    /// Creates `target`'s branch at `commit`. One that already exists is
    /// `Moved` and stays as it is.
    pub fn push_new_branch(
        &self,
        commit: &ObjectId,
        target: &PushTarget,
    ) -> Result<PushOutcome, GitError> {
        self.private().push(commit, target, "")
    }

    /// Author and message, which a rebase keeps, of every commit in `range`,
    /// the newest first.
    fn signatures(&self, range: &str) -> Result<Vec<Vec<u8>>, GitError> {
        self.oids(&["rev-list", "--max-count=250", "--no-merges", range])?
            .iter()
            .map(|commit| self.signature(commit))
            .collect()
    }

    fn signature(&self, commit: &ObjectId) -> Result<Vec<u8>, GitError> {
        self.checked(
            GitOperation::CommitAncestry,
            &[
                "log",
                "--no-show-signature",
                "--max-count=1",
                "--format=%ae%x00%at%x00%s",
                commit.as_hex(),
            ],
            LOCAL_DEADLINE,
        )
        .map(|outcome| outcome.stdout)
    }

    fn parents(&self, commit: &ObjectId) -> Result<Vec<ObjectId>, GitError> {
        let mut line = self.oids(&["rev-list", "--parents", "--max-count=1", commit.as_hex()])?;
        if line.is_empty() {
            return Err(PARSE);
        }
        line.remove(0);
        Ok(line)
    }

    fn resolve(&self, name: &str) -> Result<Option<ObjectId>, GitError> {
        let outcome = self.execute(
            GitOperation::ResolveRef,
            [
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{name}^{{commit}}"),
            ]
            .map(OsString::from)
            .to_vec(),
            false,
            LOCAL_DEADLINE,
        )?;
        match outcome.termination {
            CommandTermination::Exited { code: 0 } => {
                parse_oid(outcome.stdout.trim_ascii_end(), GitOperation::ResolveRef).map(Some)
            }
            CommandTermination::Exited { code: 1 } => Ok(None),
            _ => Err(failure(GitOperation::ResolveRef, &outcome)),
        }
    }

    fn oids(&self, args: &[&str]) -> Result<Vec<ObjectId>, GitError> {
        self.checked(GitOperation::CommitAncestry, args, LOCAL_DEADLINE)?
            .stdout
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|part| !part.is_empty())
            .map(|part| parse_oid(part, GitOperation::CommitAncestry))
            .collect()
    }

    fn checked(
        &self,
        operation: GitOperation,
        args: &[&str],
        timeout: Duration,
    ) -> Result<CommandOutcome, GitError> {
        let args = args.iter().map(OsString::from).collect();
        let outcome = self.execute(operation, args, false, timeout)?;
        if outcome.success() {
            Ok(outcome)
        } else {
            Err(failure(operation, &outcome))
        }
    }

    fn execute(
        &self,
        operation: GitOperation,
        args: Vec<OsString>,
        partial: bool,
        timeout: Duration,
    ) -> Result<CommandOutcome, GitError> {
        let mut work_tree = OsString::from("--work-tree=");
        work_tree.push(termloop_platform::subprocess_path_argument(&self.work_tree));
        let args = std::iter::once(work_tree).chain(args).collect();
        let null = || termloop_platform::null_device_path().as_os_str().to_owned();
        let mut config = PrivateGit::config();
        config.extend([
            // Git's own word for no editor at all.
            ("core.editor".into(), ":".into()),
            ("sequence.editor".into(), ":".into()),
            ("core.symlinks".into(), "false".into()),
            ("core.autocrlf".into(), "false".into()),
            ("core.quotePath".into(), "false".into()),
            ("gpg.program".into(), null()),
            ("gpg.ssh.program".into(), null()),
            ("gpg.x509.program".into(), null()),
            ("rerere.enabled".into(), "false".into()),
            ("submodule.recurse".into(), "false".into()),
            ("branch.autoSetupMerge".into(), "false".into()),
            ("advice.detachedHead".into(), "false".into()),
        ]);
        let extra = [
            ("GIT_AUTHOR_NAME", &self.identity.name),
            ("GIT_AUTHOR_EMAIL", &self.identity.email),
            ("GIT_COMMITTER_NAME", &self.identity.name),
            ("GIT_COMMITTER_EMAIL", &self.identity.email),
        ]
        .map(|(key, value)| (key.into(), value.into()))
        .to_vec();
        if !partial {
            return self.private().execute(
                operation,
                &self.work_tree,
                args,
                config,
                extra,
                None,
                timeout,
            );
        }
        let (args, environment) = self.private().command(args, config, extra);
        self.runner
            .clone()
            .with_limits(timeout, OUTPUT_MAX_BYTES)
            .execute_prepared_partial(
                operation,
                &self.work_tree,
                args,
                environment,
                &REMOVED_VARIABLES,
                None,
                timeout,
            )
    }

    fn private(&self) -> PrivateGit<'_> {
        PrivateGit {
            runner: &self.runner,
            git_dir: &self.git_dir,
            home: &self.home,
        }
    }
}

fn failure(operation: GitOperation, outcome: &CommandOutcome) -> GitError {
    if is_permission_denied(&outcome.stderr) {
        return GitError::PermissionDenied { operation };
    }
    command_failure(operation, outcome.termination, &outcome.stderr)
}

#[cfg(test)]
mod tests;
