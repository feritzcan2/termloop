//! What came onto a branch, one entry per step of its first-parent history,
//! and the diff of a stretch of it. Read-only and bounded.

use std::path::Path;
use std::time::Duration;

use termloop_platform::CommandTermination;

use crate::error::command_failure;
use crate::repository::parse_oid;
use crate::{GitError, GitOperation, GitRunner, ObjectId};

const LANDINGS_DEADLINE: Duration = Duration::from_secs(30);
const LANDINGS_OUTPUT_LIMIT: usize = 16 * 1024 * 1024;
const DIFF_DEADLINE: Duration = Duration::from_secs(15);
const DIFF_OUTPUT_LIMIT: usize = 2 * 1024 * 1024;

/// A commit of a branch's first-parent history. The message is other
/// people's text.
#[derive(Clone, PartialEq, Eq)]
pub struct BranchLanding {
    pub oid: ObjectId,
    pub parent_count: u64,
    pub committed_at_epoch_ms: u64,
    pub message: Vec<u8>,
}

impl std::fmt::Debug for BranchLanding {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BranchLanding")
            .field("parent_count", &self.parent_count)
            .field("committed_at_epoch_ms", &self.committed_at_epoch_ms)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchLandingObservation {
    /// Newest first.
    pub landings: Vec<BranchLanding>,
    /// There is more in the asked time than was returned, or the clone is
    /// shallow and cannot tell.
    pub truncated: bool,
}

impl GitRunner {
    /// The first-parent history of `tip` since `since_epoch_ms`, at most
    /// `max` commits.
    pub fn branch_landings(
        &self,
        repository_path: &Path,
        tip: &ObjectId,
        since_epoch_ms: u64,
        max: usize,
    ) -> Result<BranchLandingObservation, GitError> {
        let shallow = self
            .checked(
                GitOperation::History,
                repository_path,
                ["rev-parse", "--is-shallow-repository"],
            )?
            .stdout
            .starts_with(b"true");
        let runner = self
            .clone()
            .with_limits(LANDINGS_DEADLINE, LANDINGS_OUTPUT_LIMIT);
        let outcome = runner.checked(
            GitOperation::History,
            repository_path,
            [
                "log",
                "-z",
                "--first-parent",
                "--no-show-signature",
                "--no-color",
                "--format=%H%x00%P%x00%ct%x00%B",
                &format!("--max-count={}", max.saturating_add(1)),
                &format!("--since=@{} +0000", since_epoch_ms / 1_000),
                tip.as_hex(),
                "--",
            ],
        )?;
        let mut landings = parse_landings(&outcome.stdout)?;
        let truncated = landings.len() > max || shallow;
        landings.truncate(max);
        Ok(BranchLandingObservation {
            landings,
            truncated,
        })
    }

    /// The unified diff from `base` to `commit`, or of `commit` alone without
    /// a base. `None` when the commit is not held here or its diff is too
    /// large; a merge commit alone has none.
    pub fn landing_diff(
        &self,
        repository_path: &Path,
        base: Option<&ObjectId>,
        commit: &ObjectId,
    ) -> Result<Option<Vec<u8>>, GitError> {
        if !self.commit_exists(repository_path, commit)? {
            return Ok(None);
        }
        let mut args = vec![
            "diff-tree",
            "-p",
            "--root",
            "--no-commit-id",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
        ];
        args.extend(base.map(ObjectId::as_hex));
        args.push(commit.as_hex());
        args.push("--");
        match self.execute_with_limits(
            GitOperation::Diff,
            repository_path,
            args,
            DIFF_DEADLINE,
            DIFF_OUTPUT_LIMIT,
        ) {
            Ok(outcome) if outcome.termination == (CommandTermination::Exited { code: 0 }) => {
                Ok((!outcome.stdout.is_empty()).then_some(outcome.stdout))
            }
            Ok(outcome) => Err(command_failure(
                GitOperation::Diff,
                outcome.termination,
                &outcome.stderr,
            )),
            Err(GitError::OutputLimitExceeded { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn parse_landings(stdout: &[u8]) -> Result<Vec<BranchLanding>, GitError> {
    let malformed = || GitError::ParseFailed {
        operation: GitOperation::History,
    };
    let Some(stdout) = stdout.strip_suffix(b"\0") else {
        return if stdout.is_empty() {
            Ok(Vec::new())
        } else {
            Err(malformed())
        };
    };
    let fields = stdout.split(|byte| *byte == 0).collect::<Vec<_>>();
    if fields.len() % 4 != 0 {
        return Err(malformed());
    }
    fields
        .chunks_exact(4)
        .map(|record| {
            let seconds = std::str::from_utf8(record[2])
                .ok()
                .and_then(|seconds| seconds.trim().parse::<u64>().ok())
                .ok_or_else(malformed)?;
            Ok(BranchLanding {
                oid: parse_oid(record[0], GitOperation::History)?,
                parent_count: record[1]
                    .split(u8::is_ascii_whitespace)
                    .filter(|parent| !parent.is_empty())
                    .count() as u64,
                committed_at_epoch_ms: seconds.saturating_mul(1_000),
                message: record[3].to_vec(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support;

    struct Repository(std::path::PathBuf, GitRunner);

    impl Repository {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "termloop-landings-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&root).unwrap();
            let runner = GitRunner::discover().unwrap();
            test_support::initialize_repository(&runner, &root).unwrap();
            Self(root, runner)
        }

        fn git(&self, args: &[&str]) -> String {
            let out = test_support::git(&self.1, &self.0, args).unwrap();
            String::from_utf8(out).unwrap().trim().to_owned()
        }

        fn oid(&self, of: &str) -> ObjectId {
            ObjectId::from_hex(self.git(&["rev-parse", of]).into_bytes()).unwrap()
        }
    }

    impl Drop for Repository {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_merge_is_one_landing_and_more_than_asked_is_said() {
        let repository = Repository::new();
        repository.git(&["checkout", "-b", "work"]);
        std::fs::write(repository.0.join("a.txt"), "one\n").unwrap();
        repository.git(&["add", "."]);
        repository.git(&["commit", "-m", "Work\n\nwith a body"]);
        repository.git(&["checkout", "main"]);
        repository.git(&["merge", "--no-ff", "-m", "Merge work", "work"]);
        let tip = repository.oid("HEAD");
        let read = |max| {
            repository
                .1
                .branch_landings(&repository.0, &tip, 0, max)
                .unwrap()
        };
        let all = read(10);
        assert_eq!(
            all.landings
                .iter()
                .map(|landing| landing.parent_count)
                .collect::<Vec<_>>(),
            [2, 0]
        );
        assert_eq!(all.landings[0].oid, tip);
        assert!(!all.truncated);
        assert!(read(1).truncated);

        let work = repository.oid("work");
        let diff = |base, commit| {
            repository
                .1
                .landing_diff(&repository.0, base, commit)
                .unwrap()
        };
        let before = repository.oid("HEAD^1");
        let whole = diff(Some(&before), &tip).unwrap();
        assert_eq!(diff(None, &work), Some(whole));
        assert_eq!(diff(None, &tip), None);
        let unknown = ObjectId::from_hex(b"1".repeat(40)).unwrap();
        assert_eq!(diff(None, &unknown), None);
    }
}
