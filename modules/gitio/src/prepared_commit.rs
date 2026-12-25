//! One commit made from file contents the caller already validated, and its
//! push, in a private repository that exists only for that.
//!
//! The files come from code nobody reviewed, so nothing of theirs is ever
//! written to the file system under a name they chose. The private
//! repository is bare: contents go into numbered files of the caller's
//! private folder, from there into the object store, and paths exist only as
//! entries of a private index. There is no checkout a symlink could lead out
//! of, no filter, no hook and no configuration of anybody else.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use termloop_platform::{CommandOutcome, CommandTermination, SecureSecret};

use crate::error::{command_failure, is_permission_denied};
use crate::private_git::PrivateGit;
use crate::remote_credential::github_location;
use crate::repository::parse_oid;
use crate::{GitError, GitFailureKind, GitOperation, GitRefName, GitRunner, ObjectId};

/// Bound for the push of one small commit.
pub const PREPARED_PUSH_DEADLINE: Duration = Duration::from_secs(2 * 60);
pub(crate) const LOCAL_DEADLINE: Duration = Duration::from_secs(60);
/// Paths of one `check-ignore` call; its standard input is bounded.
const IGNORE_INPUT_MAX_BYTES: usize = 100 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparedFileMode {
    Regular,
    Executable,
}

impl PreparedFileMode {
    fn octal(self) -> &'static str {
        match self {
            Self::Regular => "100644",
            Self::Executable => "100755",
        }
    }
}

/// One path of the commit, relative to the repository's root with `/`
/// separators, and its new content. `None` deletes it.
#[derive(Clone, PartialEq, Eq)]
pub struct PreparedChange {
    pub path: String,
    pub content: Option<(PreparedFileMode, Vec<u8>)>,
}

impl std::fmt::Debug for PreparedChange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedChange")
            .field("path", &"<redacted>")
            .field("deleted", &self.content.is_none())
            .finish()
    }
}

/// One entry of the commit's whole tree: files, symlinks and submodules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedEntry {
    /// The Git mode, such as `100644`, `120000` (symlink) or `160000`
    /// (submodule).
    pub mode: String,
    pub path: Vec<u8>,
}

/// Who wrote and who committed: always the same, never the OS user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitIdentity {
    pub name: String,
    pub email: String,
}

/// The one ref a push may update, and how it is reached.
pub struct PushTarget {
    pub(crate) location: OsString,
    pub(crate) allowed_protocol: &'static str,
    pub(crate) branch: GitRefName,
    /// The whole `Authorization` header value.
    pub(crate) authorization: Option<SecureSecret>,
}

impl std::fmt::Debug for PushTarget {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PushTarget(<redacted>)")
    }
}

impl PushTarget {
    /// The branch of a github.com repository. `authorization` is the value of
    /// the `Authorization` header; it reaches Git through its environment.
    pub fn github(
        owner: &str,
        repository: &str,
        branch: &str,
        authorization: SecureSecret,
    ) -> Result<Self, GitError> {
        let location = github_location(owner, repository, GitOperation::Push)?;
        let header = std::str::from_utf8(authorization.expose()).unwrap_or_default();
        if header.is_empty() || header.bytes().any(|byte| byte.is_ascii_control()) {
            return Err(GitError::ParseFailed {
                operation: GitOperation::Push,
            });
        }
        Ok(Self {
            location: location.into(),
            allowed_protocol: "https",
            branch: branch_ref(branch)?,
            authorization: Some(authorization),
        })
    }

    /// A local bare repository standing in for the remote.
    #[cfg(any(test, feature = "test-support"))]
    pub fn local_for_tests(path: &Path, branch: &str) -> Result<Self, GitError> {
        Ok(Self {
            location: termloop_platform::subprocess_path_argument(path).into_os_string(),
            allowed_protocol: "file",
            branch: branch_ref(branch)?,
            authorization: None,
        })
    }
}

fn branch_ref(branch: &str) -> Result<GitRefName, GitError> {
    GitRefName::from_bytes(format!("refs/heads/{branch}").into_bytes())
}

/// How a push the remote answered went. A push without a clear answer is an
/// error: the ref may or may not have moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    Pushed,
    /// The branch no longer stood at the expected commit.
    Moved,
    /// The remote refused this credential.
    Unauthorized,
    /// The remote refused the update, for example a protected branch.
    Rejected,
    /// The commit changes a workflow file, and the credential lacks GitHub's
    /// own permission for those.
    WorkflowsRefused,
}

/// The private repository. Everything it wrote lives in the caller's folder,
/// which the caller removes.
pub struct PreparedRepository<'a> {
    runner: &'a GitRunner,
    git_dir: PathBuf,
    /// An always empty folder: the home of every command.
    home: PathBuf,
    contents: PathBuf,
    base: ObjectId,
}

impl GitRunner {
    /// Creates a private repository in `directory`, an empty private folder,
    /// whose index is exactly the tree of `base`. The objects are borrowed
    /// from the repository at `source_common_dir`, which is only read.
    pub fn prepare_repository(
        &self,
        directory: &Path,
        source_common_dir: &Path,
        base: &ObjectId,
    ) -> Result<PreparedRepository<'_>, GitError> {
        let repository = PreparedRepository {
            runner: self,
            git_dir: directory.join("repository.git"),
            home: directory.join("home"),
            contents: directory.join("contents"),
            base: base.clone(),
        };
        for folder in [&repository.git_dir, &repository.home, &repository.contents] {
            if folder.symlink_metadata().is_ok() {
                return Err(GitError::PathConflict);
            }
            termloop_platform::ensure_private_directory(folder).map_err(|_| IO)?;
        }
        let private = repository.private();
        private.create(base)?;
        private.borrow_objects(source_common_dir)?;
        repository.run(GitOperation::ResolveRef, ["read-tree", base.as_hex()], None)?;
        Ok(repository)
    }
}

impl PreparedRepository<'_> {
    /// Every entry of the base commit's tree.
    pub fn tracked_entries(&self) -> Result<Vec<TrackedEntry>, GitError> {
        let outcome = self.run(
            GitOperation::CommitChanges,
            ["ls-tree", "-r", "-z", "--full-tree", self.base.as_hex()],
            None,
        )?;
        outcome
            .stdout
            .split(|byte| *byte == 0)
            .filter(|record| !record.is_empty())
            .map(|record| {
                let tab = record.iter().position(|byte| *byte == b'\t').ok_or(PARSE)?;
                let mode = record
                    .get(..6)
                    .and_then(|mode| std::str::from_utf8(mode).ok())
                    .ok_or(PARSE)?;
                Ok(TrackedEntry {
                    mode: mode.to_owned(),
                    path: record[tab + 1..].to_vec(),
                })
            })
            .collect()
    }

    /// A file as the base commit has it.
    pub fn base_file(&self, path: &str) -> Result<Vec<u8>, GitError> {
        let name = format!("{}:{path}", self.base.as_hex());
        Ok(self
            .run(
                GitOperation::CommitChanges,
                ["cat-file", "blob", &name],
                None,
            )?
            .stdout)
    }

    /// Which of `paths` the base commit's own ignore rules leave out. Paths
    /// need not exist anywhere. The server's personal ignore rules and the
    /// repository's untracked ones do not count.
    pub fn ignored(&self, paths: &[String]) -> Result<Vec<String>, GitError> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        // Without a checkout Git reads ignore files from the index, and only
        // those marked as deliberately absent.
        let ignore_files = self
            .tracked_entries()?
            .into_iter()
            .filter(|entry| {
                entry.mode.starts_with("100")
                    && (entry.path == b".gitignore" || entry.path.ends_with(b"/.gitignore"))
            })
            .map(|entry| entry.path)
            .collect::<Vec<_>>();
        for input in null_separated(ignore_files.iter().map(Vec::as_slice)) {
            self.run(
                GitOperation::StagePaths,
                [
                    self.work_tree_argument(),
                    "update-index".into(),
                    "-z".into(),
                    "--skip-worktree".into(),
                    "--stdin".into(),
                ],
                Some(input),
            )?;
        }
        let mut ignored = Vec::new();
        for input in null_separated(paths.iter().map(String::as_bytes)) {
            let outcome = self.execute(
                GitOperation::Status,
                [
                    self.work_tree_argument(),
                    "check-ignore".into(),
                    "-z".into(),
                    "--stdin".into(),
                ],
                Some(input),
            )?;
            // 1: none of them is ignored.
            if !matches!(
                outcome.termination,
                CommandTermination::Exited { code: 0 | 1 }
            ) {
                return Err(command_failure(
                    GitOperation::Status,
                    outcome.termination,
                    &outcome.stderr,
                ));
            }
            for path in outcome.stdout.split(|byte| *byte == 0) {
                if !path.is_empty() {
                    ignored.push(String::from_utf8(path.to_vec()).map_err(|_| PARSE)?);
                }
            }
        }
        Ok(ignored)
    }

    /// Which of `paths` have content Git stores in another form than the
    /// checkout shows (a filter such as LFS, another encoding, or CRLF). The
    /// base commit's attributes decide.
    pub fn converted(&self, paths: &[String]) -> Result<Vec<String>, GitError> {
        const ATTRIBUTES: [&str; 4] = ["filter", "working-tree-encoding", "eol", "ident"];
        let mut converted = Vec::<String>::new();
        for input in null_separated(paths.iter().map(String::as_bytes)) {
            let mut args = vec!["check-attr", "--cached", "-z", "--stdin"];
            args.extend(ATTRIBUTES);
            let outcome = self.run(GitOperation::Status, args, Some(input))?;
            let mut fields = outcome.stdout.split(|byte| *byte == 0);
            while let (Some(path), Some(attribute), Some(value)) =
                (fields.next(), fields.next(), fields.next())
            {
                let plain = matches!(value, b"unspecified" | b"unset")
                    || (attribute == b"eol" && value == b"lf");
                if !plain {
                    let path = String::from_utf8(path.to_vec()).map_err(|_| PARSE)?;
                    if converted.last() != Some(&path) {
                        converted.push(path);
                    }
                }
            }
        }
        Ok(converted)
    }

    /// Commits exactly `changes` on top of the base commit and proves it: the
    /// result differs from its only parent in these paths and nothing else.
    /// `message` is taken as it is.
    pub fn make_commit(
        &self,
        changes: &[PreparedChange],
        identity: &CommitIdentity,
        message: &str,
    ) -> Result<ObjectId, GitError> {
        let zero = "0".repeat(self.base.as_bytes().len());
        let mut expected = Vec::with_capacity(changes.len());
        let mut deletions = Vec::new();
        let mut writes = Vec::new();
        for (index, change) in changes.iter().enumerate() {
            if change.path.is_empty() || change.path.contains(['\0', '\n']) {
                return Err(PARSE);
            }
            match &change.content {
                None => {
                    deletions.extend(format!("0 {zero}\t{}\0", change.path).into_bytes());
                    expected.push((change.path.clone().into_bytes(), None));
                }
                Some((mode, content)) => {
                    let blob = self.store(index, content)?;
                    writes.extend(
                        format!("{} {}\t{}\0", mode.octal(), blob.as_hex(), change.path)
                            .into_bytes(),
                    );
                    expected.push((
                        change.path.clone().into_bytes(),
                        Some((mode.octal().to_owned(), blob)),
                    ));
                }
            }
        }
        // Deletions first, so a folder may take the place of a file.
        for input in [deletions, writes] {
            if !input.is_empty() {
                self.run(
                    GitOperation::StagePaths,
                    ["update-index", "-z", "--index-info"],
                    Some(input),
                )?;
            }
        }
        let tree = self.oid(self.run(GitOperation::Commit, ["write-tree"], None)?)?;
        let outcome = self.checked(
            GitOperation::Commit,
            [
                "commit-tree",
                "--no-gpg-sign",
                "-p",
                self.base.as_hex(),
                "-F",
                "-",
                tree.as_hex(),
            ]
            .map(OsString::from)
            .to_vec(),
            Some(message.as_bytes().to_vec()),
            [
                ("GIT_AUTHOR_NAME", &identity.name),
                ("GIT_AUTHOR_EMAIL", &identity.email),
                ("GIT_COMMITTER_NAME", &identity.name),
                ("GIT_COMMITTER_EMAIL", &identity.email),
            ]
            .map(|(key, value)| (key.into(), value.into()))
            .to_vec(),
            LOCAL_DEADLINE,
        )?;
        let commit = self.oid(outcome)?;
        expected.sort_by(|left, right| left.0.cmp(&right.0));
        if self.changed_paths(&commit)? != expected {
            return Err(GitError::CheckoutContentChanged);
        }
        Ok(commit)
    }

    /// Updates `target`'s branch from the base commit to `commit`, whose only
    /// parent the base commit is. No other ref is named, and the remote
    /// itself compares the branch with the base commit before it moves it.
    pub fn push(&self, commit: &ObjectId, target: &PushTarget) -> Result<PushOutcome, GitError> {
        self.push_expecting(commit, target, self.base.as_hex())
    }

    /// Creates `target`'s branch at `commit`, whose only parent the base
    /// commit is. A branch that already exists is `Moved` and stays as it is:
    /// the remote itself makes sure of that.
    pub fn push_new_branch(
        &self,
        commit: &ObjectId,
        target: &PushTarget,
    ) -> Result<PushOutcome, GitError> {
        // An empty expected value means "must not exist".
        self.push_expecting(commit, target, "")
    }

    fn push_expecting(
        &self,
        commit: &ObjectId,
        target: &PushTarget,
        expected: &str,
    ) -> Result<PushOutcome, GitError> {
        // The caller's commit must be the one step it says it is.
        if self
            .only_parent(commit)?
            .is_none_or(|parent| parent != self.base)
        {
            return Err(GitError::SourceControlRejected(
                crate::SourceControlRejection::PushRejected,
            ));
        }
        self.private().push(commit, target, expected)
    }

    fn only_parent(&self, commit: &ObjectId) -> Result<Option<ObjectId>, GitError> {
        let outcome = self.run(
            GitOperation::CommitAncestry,
            ["rev-list", "--parents", "--max-count=1", commit.as_hex()],
            None,
        )?;
        let line = outcome
            .stdout
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        match line.as_slice() {
            [_, parent] => parse_oid(parent, GitOperation::CommitAncestry).map(Some),
            _ => Ok(None),
        }
    }

    /// Writes one content under a number of our own and stores it unfiltered.
    fn store(&self, index: usize, content: &[u8]) -> Result<ObjectId, GitError> {
        let file = self.contents.join(index.to_string());
        termloop_platform::create_private_file(&file, content).map_err(|_| {
            GitError::CommandFailed {
                operation: GitOperation::StagePaths,
                kind: GitFailureKind::Io,
                termination: None,
            }
        })?;
        let outcome = self.run(
            GitOperation::StagePaths,
            [
                OsString::from("hash-object"),
                "-w".into(),
                "--no-filters".into(),
                "--".into(),
                termloop_platform::subprocess_path_argument(&file).into_os_string(),
            ],
            None,
        )?;
        self.oid(outcome)
    }

    #[allow(clippy::type_complexity)]
    fn changed_paths(
        &self,
        commit: &ObjectId,
    ) -> Result<Vec<(Vec<u8>, Option<(String, ObjectId)>)>, GitError> {
        let outcome = self.run(
            GitOperation::CommitChanges,
            [
                "diff-tree",
                "-r",
                "-z",
                "--raw",
                "--no-renames",
                "--full-index",
                self.base.as_hex(),
                commit.as_hex(),
            ],
            None,
        )?;
        let mut fields = outcome.stdout.split(|byte| *byte == 0);
        let mut changed = Vec::new();
        while let (Some(facts), Some(path)) = (fields.next(), fields.next()) {
            // `:<old mode> <new mode> <old id> <new id> <status>`
            let facts = std::str::from_utf8(facts).map_err(|_| PARSE)?;
            let facts = facts.split(' ').collect::<Vec<_>>();
            let [_, mode, _, id, status] = facts.as_slice() else {
                return Err(PARSE);
            };
            let after = if *status == "D" {
                None
            } else {
                Some((
                    (*mode).to_owned(),
                    parse_oid(id.as_bytes(), GitOperation::CommitChanges)?,
                ))
            };
            changed.push((path.to_vec(), after));
        }
        changed.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(changed)
    }

    fn oid(&self, outcome: CommandOutcome) -> Result<ObjectId, GitError> {
        parse_oid(outcome.stdout.trim_ascii_end(), GitOperation::Commit)
    }

    fn work_tree_argument(&self) -> OsString {
        let mut argument = OsString::from("--work-tree=");
        argument.push(termloop_platform::subprocess_path_argument(&self.home));
        argument
    }

    fn run<I, S>(
        &self,
        operation: GitOperation,
        args: I,
        stdin: Option<Vec<u8>>,
    ) -> Result<CommandOutcome, GitError>
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.checked(
            operation,
            args.into_iter().map(Into::into).collect(),
            stdin,
            Vec::new(),
            LOCAL_DEADLINE,
        )
    }

    fn checked(
        &self,
        operation: GitOperation,
        args: Vec<OsString>,
        stdin: Option<Vec<u8>>,
        environment: Vec<(OsString, OsString)>,
        timeout: Duration,
    ) -> Result<CommandOutcome, GitError> {
        let outcome = self.execute_with(
            operation,
            args,
            PrivateGit::config(),
            environment,
            stdin,
            timeout,
        )?;
        if outcome.success() {
            return Ok(outcome);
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

    fn execute<I, S>(
        &self,
        operation: GitOperation,
        args: I,
        stdin: Option<Vec<u8>>,
    ) -> Result<CommandOutcome, GitError>
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.execute_with(
            operation,
            args.into_iter().map(Into::into).collect(),
            PrivateGit::config(),
            Vec::new(),
            stdin,
            LOCAL_DEADLINE,
        )
    }

    fn execute_with(
        &self,
        operation: GitOperation,
        args: Vec<OsString>,
        config: Vec<(OsString, OsString)>,
        extra: Vec<(OsString, OsString)>,
        stdin: Option<Vec<u8>>,
        timeout: Duration,
    ) -> Result<CommandOutcome, GitError> {
        self.private()
            .execute(operation, &self.home, args, config, extra, stdin, timeout)
    }

    fn private(&self) -> PrivateGit<'_> {
        PrivateGit {
            runner: self.runner,
            git_dir: &self.git_dir,
            home: &self.home,
        }
    }
}

pub(crate) const IO: GitError = GitError::CommandFailed {
    operation: GitOperation::RepositoryIdentity,
    kind: GitFailureKind::Io,
    termination: None,
};
pub(crate) const PARSE: GitError = GitError::ParseFailed {
    operation: GitOperation::CommitChanges,
};

/// `items` as NUL-terminated inputs, each within Git's standard input bound.
fn null_separated<'a>(items: impl Iterator<Item = &'a [u8]>) -> Vec<Vec<u8>> {
    let mut inputs = vec![Vec::new()];
    for item in items {
        let current = inputs.last_mut().expect("one input always exists");
        if !current.is_empty() && current.len() + item.len() + 1 > IGNORE_INPUT_MAX_BYTES {
            inputs.push(Vec::new());
        }
        let current = inputs.last_mut().expect("one input always exists");
        current.extend_from_slice(item);
        current.push(0);
    }
    inputs.retain(|input| !input.is_empty());
    inputs
}

#[cfg(test)]
mod tests;
