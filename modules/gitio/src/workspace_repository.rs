//! A small repository of its own for a copy of one commit's files, for tools
//! that ask Git what they build: one commit without a parent, by nobody in
//! particular, on one branch.
//!
//! It is given to code nobody reviewed. So it holds that commit's files and
//! nothing else of the repository they come from: no history, no remote, no
//! hook, no configuration, and no way back to the objects there. Nothing is
//! ever read back from it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use termloop_platform::CommandOutcome;

use crate::error::command_failure;
use crate::prepared_commit::{IO, PARSE};
use crate::private_git::PrivateGit;
use crate::repository::parse_oid;
use crate::{GitError, GitOperation, GitRefName, GitRunner, ObjectId};

/// Writing all files of a large commit into one pack.
const PACK_DEADLINE: Duration = Duration::from_secs(60);
const STEP_DEADLINE: Duration = Duration::from_secs(15);
/// Only a history that quickly shows its last version tag is asked.
const TAG_DEADLINE: Duration = Duration::from_secs(3);
const NAME: &str = "TermLoop";
const EMAIL: &str = "termloop@localhost";

/// Which files, and what they are called.
#[derive(Debug, Clone, Copy)]
pub struct WorkspaceCommit<'a> {
    pub commit: &'a ObjectId,
    /// The folder of the repository that is copied, with `/` and without one
    /// at its end; empty for all of it.
    pub folder: &'a str,
    pub branch: &'a str,
}

impl GitRunner {
    /// Writes the repository into `directory`, an empty folder, from the one
    /// whose common directory is `source_common_dir`, and returns where it
    /// is. It is laid out as the `.git` of a checkout.
    pub fn write_workspace_repository(
        &self,
        directory: &Path,
        source_common_dir: &Path,
        copied: WorkspaceCommit<'_>,
    ) -> Result<PathBuf, GitError> {
        let branch = GitRefName::from_bytes(format!("refs/heads/{}", copied.branch).into_bytes())?;
        let branch = String::from_utf8(branch.as_bytes().to_vec()).map_err(|_| PARSE)?;
        let (home, git_dir) = (directory.join("home"), directory.join("repository"));
        for folder in [&home, &git_dir] {
            std::fs::create_dir(folder).map_err(|_| IO)?;
        }
        let source = Steps(PrivateGit {
            runner: self,
            git_dir: source_common_dir,
            home: &home,
        });
        let made = Steps(PrivateGit {
            runner: self,
            git_dir: &git_dir,
            home: &home,
        });
        made.0.create(copied.commit)?;

        let commit = copied.commit.as_hex();
        let tree = if copied.folder.is_empty() {
            format!("{commit}^{{tree}}")
        } else {
            format!("{commit}:{}", copied.folder)
        };
        let tree = source.oid(&["rev-parse", "--verify", "--end-of-options", &tree])?;
        let date = source.line(&["show", "--no-patch", "--format=%cI", commit])?;

        // Only for as long as the pack is written does it see the others.
        made.0.borrow_objects(source_common_dir)?;
        let pack = git_dir.join("objects").join("pack").join("pack");
        let pack = termloop_platform::subprocess_path_argument(&pack).into_os_string();
        made.run(
            ["pack-objects", "--quiet", "--revs", "--window=0"]
                .map(OsString::from)
                .into_iter()
                .chain([pack])
                .collect(),
            Some(format!("{}\n", tree.as_hex()).into_bytes()),
            vec![],
            PACK_DEADLINE,
        )?;
        std::fs::remove_dir_all(git_dir.join("objects").join("info")).map_err(|_| IO)?;
        match std::fs::remove_file(git_dir.join("shallow")) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(IO),
            _ => {}
        }

        let new = made.run(
            ["commit-tree", "--no-gpg-sign", "-F", "-", tree.as_hex()]
                .map(OsString::from)
                .to_vec(),
            Some(format!("Copy of {commit}\n").into_bytes()),
            [
                ("GIT_AUTHOR_NAME", NAME),
                ("GIT_AUTHOR_EMAIL", EMAIL),
                ("GIT_AUTHOR_DATE", &date),
                ("GIT_COMMITTER_NAME", NAME),
                ("GIT_COMMITTER_EMAIL", EMAIL),
                ("GIT_COMMITTER_DATE", &date),
            ]
            .map(|(key, value)| (key.into(), value.into()))
            .to_vec(),
            STEP_DEADLINE,
        )?;
        let new = parse_oid(new.stdout.trim_ascii(), GitOperation::Commit)?;
        made.line(&["update-ref", &branch, new.as_hex()])?;
        made.line(&["symbolic-ref", "HEAD", &branch])?;
        if let Some(tag) = source.version_tag(commit) {
            made.line(&["update-ref", &format!("refs/tags/{tag}"), new.as_hex()])?;
        }
        made.line(&["read-tree", new.as_hex()])?;
        for (key, value) in [
            ("user.name", NAME),
            ("user.email", EMAIL),
            ("core.bare", "false"),
        ] {
            made.line(&["config", "--local", key, value])?;
        }
        Ok(git_dir)
    }
}

struct Steps<'a>(PrivateGit<'a>);

impl Steps<'_> {
    fn run(
        &self,
        args: Vec<OsString>,
        stdin: Option<Vec<u8>>,
        environment: Vec<(OsString, OsString)>,
        timeout: Duration,
    ) -> Result<CommandOutcome, GitError> {
        let outcome = self.0.execute(
            GitOperation::Commit,
            self.0.home,
            args,
            PrivateGit::config(),
            environment,
            stdin,
            timeout,
        )?;
        if outcome.success() {
            return Ok(outcome);
        }
        Err(command_failure(
            GitOperation::Commit,
            outcome.termination,
            &outcome.stderr,
        ))
    }

    fn line(&self, args: &[&str]) -> Result<String, GitError> {
        self.line_within(args, STEP_DEADLINE)
    }

    fn line_within(&self, args: &[&str], timeout: Duration) -> Result<String, GitError> {
        let args = args.iter().map(OsString::from).collect();
        let outcome = self.run(args, None, vec![], timeout)?;
        let text = String::from_utf8(outcome.stdout).map_err(|_| PARSE)?;
        Ok(text.trim().to_owned())
    }

    fn oid(&self, args: &[&str]) -> Result<ObjectId, GitError> {
        parse_oid(self.line(args)?.as_bytes(), GitOperation::Commit)
    }

    /// The last version the commit's history was released as.
    fn version_tag(&self, commit: &str) -> Option<String> {
        let tag = self
            .line_within(
                &[
                    "describe",
                    "--tags",
                    "--abbrev=0",
                    "--candidates=1",
                    "--match=v[0-9]*",
                    "--match=[0-9]*",
                    commit,
                ],
                TAG_DEADLINE,
            )
            .ok()?;
        GitRefName::from_bytes(format!("refs/tags/{tag}").into_bytes()).ok()?;
        (tag.len() <= 100).then_some(tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(folder: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .env("GIT_CONFIG_GLOBAL", termloop_platform::null_device_path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=Dana", "-c", "user.email=dana@example.com"])
            .args(args)
            .current_dir(folder)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    struct Source(PathBuf);

    impl Source {
        /// Two commits, the first one released.
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "termloop-workspace-repository-{}",
                termloop_platform::generate_uuid_v4()
            ));
            let source = root.join("source");
            std::fs::create_dir_all(source.join("sub")).unwrap();
            git(&source, &["init", "-q", "-b", "develop"]);
            std::fs::write(source.join("secret.txt"), "old secret").unwrap();
            git(&source, &["add", "."]);
            git(&source, &["commit", "-q", "-m", "the first"]);
            git(&source, &["tag", "v1.2.3"]);
            git(&source, &["tag", "nightly"]);
            git(&source, &["rm", "-q", "secret.txt"]);
            std::fs::create_dir_all(source.join("sub")).unwrap();
            std::fs::write(source.join("a.txt"), "a\n").unwrap();
            std::fs::write(source.join("sub").join("b.txt"), "b\n").unwrap();
            git(&source, &["add", "."]);
            git(&source, &["commit", "-q", "-m", "the second"]);
            git(
                &source,
                &["remote", "add", "origin", "https://example.com/x.git"],
            );
            Self(root)
        }

        fn copy(&self, folder: &str, name: &str) -> Result<PathBuf, GitError> {
            let source = self.0.join("source");
            let commit =
                ObjectId::from_hex(git(&source, &["rev-parse", "HEAD"]).into_bytes()).unwrap();
            let directory = self.0.join(name);
            std::fs::create_dir(&directory).unwrap();
            GitRunner::discover().unwrap().write_workspace_repository(
                &directory,
                &source.join(".git"),
                WorkspaceCommit {
                    commit: &commit,
                    folder,
                    branch: "develop",
                },
            )
        }

        fn checkout(&self, repository: &Path, files: &Path, name: &str) -> PathBuf {
            let checkout = self.0.join(name);
            std::fs::create_dir(&checkout).unwrap();
            std::fs::rename(repository, checkout.join(".git")).unwrap();
            for file in ["a.txt", "b.txt", "sub/b.txt"] {
                if files.join(file).is_file() {
                    std::fs::create_dir_all(checkout.join(file).parent().unwrap()).unwrap();
                    std::fs::copy(files.join(file), checkout.join(file)).unwrap();
                }
            }
            checkout
        }
    }

    impl Drop for Source {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_copy_is_one_clean_commit_and_nothing_else_of_its_repository() {
        let source = Source::new();
        let files = source.0.join("source");
        let repository = source.copy("", "copy").unwrap();
        let old = git(&files, &["rev-parse", "HEAD~1"]);
        let secret = git(&files, &["rev-parse", "HEAD~1:secret.txt"]);
        let checkout = source.checkout(&repository, &files, "checkout");

        assert_eq!(git(&checkout, &["status", "--porcelain"]), "");
        assert_eq!(git(&checkout, &["fsck", "--full", "--strict"]), "");
        assert_eq!(git(&checkout, &["branch", "--show-current"]), "develop");
        assert_eq!(git(&checkout, &["rev-list", "--count", "--all"]), "1");
        assert_eq!(git(&checkout, &["describe", "--tags"]), "v1.2.3");
        assert_eq!(git(&checkout, &["tag"]), "v1.2.3");
        assert_eq!(git(&checkout, &["remote"]), "");
        assert_eq!(
            git(&checkout, &["log", "--format=%an %ae %cn %ce"]),
            "TermLoop termloop@localhost TermLoop termloop@localhost"
        );
        assert_eq!(
            git(&checkout, &["log", "--format=%cI %aI"]),
            git(&files, &["log", "-1", "--format=%cI %cI"])
        );
        let objects = git(
            &checkout,
            &["cat-file", "--batch-all-objects", "--batch-check"],
        );
        assert!(!objects.contains(&old) && !objects.contains(&secret));
        let inside = checkout.join(".git");
        for absent in ["hooks", "shallow", "objects/info", "logs"] {
            assert!(!inside.join(absent).exists(), "{absent}");
        }
        let config = std::fs::read_to_string(inside.join("config")).unwrap();
        assert!(!config.contains("example.com") && !config.contains("remote"));
    }

    #[test]
    fn a_folder_of_a_repository_becomes_one_of_its_own() {
        let source = Source::new();
        let repository = source.copy("sub", "copy").unwrap();
        let checkout = source.checkout(
            &repository,
            &source.0.join("source").join("sub"),
            "checkout",
        );
        assert_eq!(git(&checkout, &["ls-files"]), "b.txt");
        assert_eq!(git(&checkout, &["status", "--porcelain"]), "");
        assert!(source.copy("absent", "other").is_err());
    }
}
