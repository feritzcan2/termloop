use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::{command_failure, contains, is_permission_denied};
use crate::mutation::is_remote_unavailable;
use crate::{GitError, GitOperation, GitRunner};

/// Bound for one whole clone. A large repository over a slow link takes
/// minutes; a hung transfer must still end.
pub const CLONE_GIT_DEADLINE: Duration = Duration::from_secs(15 * 60);

/// Where a clone reads from. The transport is fixed per source and enforced
/// through Git's own protocol allowlist, so a redirect or a crafted URL can
/// never switch to `file:`, `ext::`, `ssh` or anything else.
#[derive(Clone, PartialEq, Eq)]
pub struct CloneSource {
    location: OsString,
    allowed_protocol: &'static str,
}

impl std::fmt::Debug for CloneSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CloneSource")
            .field("location", &"<redacted>")
            .field("allowed_protocol", &self.allowed_protocol)
            .finish()
    }
}

impl CloneSource {
    /// An `https://` URL the caller already validated. It carries no
    /// credentials: Git authenticates with the runner's
    /// [`crate::GitHubReadCredential`], else with the OS user's own credential
    /// helpers (for example `gh auth setup-git`), never with argv or the URL.
    pub fn https(url: &str) -> Result<Self, GitError> {
        if !url.starts_with("https://")
            || url.contains('@')
            || url
                .bytes()
                .any(|byte| byte.is_ascii_control() || byte == b' ')
        {
            return Err(GitError::ParseFailed {
                operation: GitOperation::Clone,
            });
        }
        Ok(Self {
            location: OsString::from(url),
            allowed_protocol: "https",
        })
    }

    /// A local repository, for hermetic tests of callers.
    #[cfg(any(test, feature = "test-support"))]
    pub fn local_for_tests(path: &Path) -> Self {
        Self {
            location: termloop_platform::subprocess_path_argument(path).into_os_string(),
            allowed_protocol: "file",
        }
    }
}

impl GitRunner {
    /// Clones `source` into `destination`, which must not exist yet; its
    /// parent must. Checks out the remote's default branch, keeps every
    /// remote branch as `refs/remotes/origin/*`, and does not recurse into
    /// submodules. Never prompts (`GIT_TERMINAL_PROMPT=0`).
    ///
    /// On failure or timeout the destination may hold a partial clone: the
    /// caller owns it and must remove it.
    pub fn clone_repository(
        &self,
        source: &CloneSource,
        destination: &Path,
        timeout: Duration,
    ) -> Result<(), GitError> {
        let parent = destination.parent().ok_or(GitError::PathConflict)?;
        if destination.symlink_metadata().is_ok() {
            return Err(GitError::PathConflict);
        }
        let destination: PathBuf = termloop_platform::subprocess_path_argument(destination);
        let args = [
            OsString::from("clone"),
            OsString::from("--quiet"),
            OsString::from("--no-recurse-submodules"),
            OsString::from("--origin"),
            OsString::from("origin"),
            OsString::from("--"),
            source.location.clone(),
            destination.into_os_string(),
        ];
        let outcome = match &self.read_credential {
            Some(credential) => self.execute_with_credential(
                GitOperation::Clone,
                parent,
                args.to_vec(),
                credential,
                timeout,
            )?,
            None => self.execute_with_environment(
                GitOperation::Clone,
                parent,
                args,
                &[("GIT_ALLOW_PROTOCOL", source.allowed_protocol)],
                timeout,
            )?,
        };
        if outcome.success() {
            return Ok(());
        }
        Err(classify_clone_failure(outcome.termination, &outcome.stderr))
    }
}

fn classify_clone_failure(
    termination: termloop_platform::CommandTermination,
    stderr: &[u8],
) -> GitError {
    if contains(stderr, b"already exists and is not an empty directory") {
        return GitError::PathConflict;
    }
    if [
        &b"Repository not found"[..],
        b"repository not found",
        b"does not appear to be a git repository",
        b"' does not exist",
        b"could not read Username",
        b"could not read Password",
        b"terminal prompts disabled",
        b"Authentication failed",
        b"The requested URL returned error: 401",
        b"The requested URL returned error: 403",
        b"The requested URL returned error: 404",
    ]
    .iter()
    .any(|needle| contains(stderr, needle))
    {
        return GitError::RemoteRepositoryNotFound;
    }
    if is_remote_unavailable(stderr) {
        return GitError::RemoteUnavailable;
    }
    if is_permission_denied(stderr) {
        return GitError::PermissionDenied {
            operation: GitOperation::Clone,
        };
    }
    command_failure(GitOperation::Clone, termination, stderr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use termloop_platform::CommandTermination;

    fn exit() -> CommandTermination {
        CommandTermination::Exited { code: 128 }
    }

    #[test]
    fn https_sources_refuse_credentials_and_other_transports() {
        assert!(CloneSource::https("https://github.com/octo/repo.git").is_ok());
        for hostile in [
            "http://github.com/octo/repo.git",
            "https://token@github.com/octo/repo.git",
            "https://user:secret@github.com/octo/repo.git",
            "file:///etc",
            "ext::sh -c touch% /tmp/pwned",
            "git@github.com:octo/repo.git",
            "--upload-pack=touch /tmp/pwned",
            "https://github.com/octo/repo.git\n",
            "https://github.com/octo/re po.git",
        ] {
            assert!(CloneSource::https(hostile).is_err(), "{hostile}");
        }
        let debug = format!(
            "{:?}",
            CloneSource::https("https://github.com/octo/repo").unwrap()
        );
        assert!(!debug.contains("octo"), "{debug}");
    }

    #[test]
    fn clone_failures_are_typed_and_never_carry_git_output() {
        assert!(matches!(
            classify_clone_failure(exit(), b"remote: Repository not found.\nfatal: repository 'https://github.com/a/b.git/' not found\n"),
            GitError::RemoteRepositoryNotFound
        ));
        assert!(matches!(
            classify_clone_failure(exit(), b"fatal: could not read Username for 'https://github.com': terminal prompts disabled\n"),
            GitError::RemoteRepositoryNotFound
        ));
        assert!(matches!(
            classify_clone_failure(exit(), b"fatal: unable to access 'https://github.com/a/b.git/': Could not resolve host: github.com\n"),
            GitError::RemoteUnavailable
        ));
        assert!(matches!(
            classify_clone_failure(
                exit(),
                b"fatal: destination path 'x' already exists and is not an empty directory.\n"
            ),
            GitError::PathConflict
        ));
        let other =
            classify_clone_failure(exit(), b"fatal: https://github.com/secret-owner/x odd\n");
        assert!(!other.to_string().contains("secret-owner"), "{other}");
    }

    #[test]
    fn clones_a_local_repository_and_refuses_an_existing_destination() {
        let runner = GitRunner::discover().unwrap();
        let root = std::env::temp_dir().join(format!(
            "termloop-gitio-clone-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let upstream = root.join("upstream");
        std::fs::create_dir_all(&upstream).unwrap();
        crate::test_support::initialize_repository(&runner, &upstream).unwrap();
        crate::test_support::create_branch(&runner, &upstream, "development").unwrap();

        let destination = root.join("clone");
        runner
            .clone_repository(
                &CloneSource::local_for_tests(&upstream),
                &destination,
                Duration::from_secs(60),
            )
            .unwrap();
        let remote_branches = runner.list_remote_branches(&destination).unwrap();
        let names = remote_branches
            .branches
            .iter()
            .map(|reference| String::from_utf8_lossy(reference.as_bytes()).into_owned())
            .collect::<Vec<_>>();
        assert!(
            names.contains(&"refs/remotes/origin/development".to_owned()),
            "{names:?}"
        );

        assert!(matches!(
            runner.clone_repository(
                &CloneSource::local_for_tests(&upstream),
                &destination,
                Duration::from_secs(60),
            ),
            Err(GitError::PathConflict)
        ));
        assert!(matches!(
            runner.clone_repository(
                &CloneSource::local_for_tests(&root.join("missing")),
                &root.join("second"),
                Duration::from_secs(60),
            ),
            Err(GitError::RemoteRepositoryNotFound)
        ));
        // A file source never passes the https-only allowlist.
        let https_only = CloneSource {
            location: termloop_platform::subprocess_path_argument(&upstream).into_os_string(),
            allowed_protocol: "https",
        };
        assert!(
            runner
                .clone_repository(&https_only, &root.join("third"), Duration::from_secs(60))
                .is_err()
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
