//! A private repository of the daemon and how every Git command runs in it:
//! with none of the user's, the system's, or another repository's
//! configuration, no hook, helper, editor, or filter, and no remote but the
//! one a push or fetch names.

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use termloop_platform::{CommandOutcome, SecureSecret};

use crate::error::{command_failure, contains, is_permission_denied};
use crate::mutation::is_remote_unavailable;
use crate::prepared_commit::{
    IO, LOCAL_DEADLINE, PARSE, PREPARED_PUSH_DEADLINE, PushOutcome, PushTarget,
};
use crate::{GitError, GitOperation, GitRunner, ObjectId};

/// Variables of the daemon's own environment that would change where Git
/// reads configuration or credentials from, or what it prints.
pub(crate) const REMOVED_VARIABLES: [&str; 23] = [
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_SSL_NO_VERIFY",
    "GIT_CURL_VERBOSE",
    "GIT_TRACE_REFSPEC",
    "GIT_EXTERNAL_DIFF",
    "GIT_ATTR_SOURCE",
    "GIT_TEMPLATE_DIR",
    "GIT_DEFAULT_HASH",
    "GIT_DEFAULT_REF_FORMAT",
    "GIT_QUARANTINE_PATH",
    "GIT_GRAFT_FILE",
    "GIT_PROTOCOL",
    "GIT_PROTOCOL_FROM_USER",
    "GIT_PROXY_COMMAND",
    "GIT_EDITOR",
    "GIT_AUTHOR_DATE",
    "GIT_COMMITTER_DATE",
    "GIT_LITERAL_PATHSPECS",
    "GIT_GLOB_PATHSPECS",
    "GIT_ICASE_PATHSPECS",
];

pub(crate) struct PrivateGit<'a> {
    pub(crate) runner: &'a GitRunner,
    pub(crate) git_dir: &'a Path,
    /// An always empty folder: the home of every command.
    pub(crate) home: &'a Path,
}

impl PrivateGit<'_> {
    /// Makes an empty bare repository with the object format of `like`.
    pub(crate) fn create(&self, like: &ObjectId) -> Result<(), GitError> {
        let format = if like.as_bytes().len() == 64 {
            "--object-format=sha256"
        } else {
            "--object-format=sha1"
        };
        let outcome = self.execute(
            GitOperation::RepositoryIdentity,
            self.home,
            ["init", "--quiet", "--bare", "--template=", format]
                .map(OsString::from)
                .to_vec(),
            Self::config(),
            Vec::new(),
            None,
            LOCAL_DEADLINE,
        )?;
        if outcome.success() {
            return Ok(());
        }
        if is_permission_denied(&outcome.stderr) {
            return Err(GitError::PermissionDenied {
                operation: GitOperation::RepositoryIdentity,
            });
        }
        Err(command_failure(
            GitOperation::RepositoryIdentity,
            outcome.termination,
            &outcome.stderr,
        ))
    }

    /// Lets it read, and never write, the objects of the repository at
    /// `source_common_dir`.
    pub(crate) fn borrow_objects(&self, source_common_dir: &Path) -> Result<(), GitError> {
        let objects = source_common_dir.join("objects");
        let objects = termloop_platform::subprocess_path_argument(&objects);
        // One path per line, and a quoted or commented line means something
        // else: a folder written like that is refused.
        let line = objects
            .to_str()
            .filter(|path| {
                objects.is_absolute()
                    && !path.contains(['\n', '\r'])
                    && !path.starts_with(['"', '#'])
            })
            .ok_or(GitError::PathConflict)?;
        let info = self.git_dir.join("objects").join("info");
        std::fs::create_dir_all(&info).map_err(|_| IO)?;
        std::fs::write(info.join("alternates"), format!("{line}\n")).map_err(|_| IO)?;
        // History the source does not have must not look like damage.
        match std::fs::read(source_common_dir.join("shallow")) {
            Ok(shallow) => {
                std::fs::write(self.git_dir.join("shallow"), shallow).map_err(|_| IO)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(IO),
        }
        Ok(())
    }

    /// The configuration of every command: only this and the private
    /// repository's own file, never the user's or the system's.
    pub(crate) fn config() -> Vec<(OsString, OsString)> {
        let null = termloop_platform::null_device_path().as_os_str().to_owned();
        let mut config = crate::command::injected_git_config(
            termloop_platform::host_requires_long_path_opt_in(),
        )
        .into_iter()
        .map(|(key, value)| (OsString::from(key), OsString::from(value)))
        .collect::<Vec<_>>();
        config.extend([
            ("core.hooksPath".into(), null.clone()),
            ("core.excludesFile".into(), null.clone()),
            ("core.attributesFile".into(), null),
            ("core.protectHFS".into(), "true".into()),
            ("core.protectNTFS".into(), "true".into()),
            // An empty value clears every helper configured before it.
            ("credential.helper".into(), "".into()),
            ("credential.interactive".into(), "false".into()),
            ("core.askPass".into(), "".into()),
            ("http.followRedirects".into(), "false".into()),
            ("http.sslVerify".into(), "true".into()),
            ("push.gpgSign".into(), "false".into()),
            ("commit.gpgSign".into(), "false".into()),
            ("gc.auto".into(), "0".into()),
            ("maintenance.auto".into(), "false".into()),
        ]);
        config
    }

    /// The same for the one command that talks to the remote.
    pub(crate) fn with_authorization(
        authorization: Option<&SecureSecret>,
    ) -> Result<Vec<(OsString, OsString)>, GitError> {
        let mut config = Self::config();
        if let Some(authorization) = authorization {
            let mut header = "AUTHORIZATION: ".to_owned();
            header.push_str(std::str::from_utf8(authorization.expose()).map_err(|_| PARSE)?);
            config.push(("http.https://github.com/.extraHeader".into(), header.into()));
        }
        Ok(config)
    }

    /// Moves `target`'s branch from `expected` to `commit`; empty means that
    /// it must not exist. No other ref is named, and the remote itself
    /// compares.
    pub(crate) fn push(
        &self,
        commit: &ObjectId,
        target: &PushTarget,
        expected: &str,
    ) -> Result<PushOutcome, GitError> {
        let branch = String::from_utf8(target.branch.as_bytes().to_vec()).map_err(|_| PARSE)?;
        let mut args = [
            "push",
            "--porcelain",
            "--no-verify",
            "--no-signed",
            "--no-follow-tags",
            "--no-progress",
            "--recurse-submodules=no",
        ]
        .map(OsString::from)
        .to_vec();
        args.push(format!("--force-with-lease={branch}:{expected}").into());
        args.push("--".into());
        args.push(target.location.clone());
        args.push(format!("{}:{branch}", commit.as_hex()).into());
        let config = Self::with_authorization(target.authorization.as_ref())?;
        let outcome = self.execute(
            GitOperation::Push,
            self.home,
            args,
            config,
            vec![("GIT_ALLOW_PROTOCOL".into(), target.allowed_protocol.into())],
            None,
            PREPARED_PUSH_DEADLINE,
        )?;
        if outcome.success() {
            return Ok(PushOutcome::Pushed);
        }
        classify_push(&outcome)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute(
        &self,
        operation: GitOperation,
        cwd: &Path,
        args: Vec<OsString>,
        config: Vec<(OsString, OsString)>,
        extra: Vec<(OsString, OsString)>,
        stdin: Option<Vec<u8>>,
        timeout: Duration,
    ) -> Result<CommandOutcome, GitError> {
        let (args, environment) = self.command(args, config, extra);
        self.runner.execute_prepared(
            operation,
            cwd,
            args,
            environment,
            &REMOVED_VARIABLES,
            stdin,
            timeout,
        )
    }

    /// The whole argument vector and environment of one command.
    pub(crate) fn command(
        &self,
        args: Vec<OsString>,
        config: Vec<(OsString, OsString)>,
        extra: Vec<(OsString, OsString)>,
    ) -> (Vec<OsString>, Vec<(OsString, OsString)>) {
        let null = termloop_platform::null_device_path().as_os_str().to_owned();
        let home = termloop_platform::subprocess_path_argument(self.home).into_os_string();
        let mut environment: Vec<(OsString, OsString)> = vec![
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_CONFIG_SYSTEM".into(), null.clone()),
            ("GIT_CONFIG_GLOBAL".into(), null),
            ("GIT_ATTR_NOSYSTEM".into(), "1".into()),
            ("GIT_NO_REPLACE_OBJECTS".into(), "1".into()),
            // Nothing is fetched to complete a partial clone.
            ("GIT_NO_LAZY_FETCH".into(), "1".into()),
            // Where Git, and its HTTP library's `.netrc`, look for a home.
            ("HOME".into(), home.clone()),
            ("USERPROFILE".into(), home.clone()),
            ("XDG_CONFIG_HOME".into(), home),
            // Local commands reach no remote at all.
            ("GIT_ALLOW_PROTOCOL".into(), "none".into()),
            ("GIT_CONFIG_COUNT".into(), config.len().to_string().into()),
        ];
        for (index, (key, value)) in config.into_iter().enumerate() {
            environment.push((format!("GIT_CONFIG_KEY_{index}").into(), key));
            environment.push((format!("GIT_CONFIG_VALUE_{index}").into(), value));
        }
        environment.extend(extra);
        let mut git_dir = OsString::from("--git-dir=");
        git_dir.push(termloop_platform::subprocess_path_argument(self.git_dir));
        (std::iter::once(git_dir).chain(args).collect(), environment)
    }
}

/// Git says per ref on standard output how the remote answered. Its words
/// are only matched, never passed on.
fn classify_push(outcome: &CommandOutcome) -> Result<PushOutcome, GitError> {
    let stdout = &outcome.stdout;
    if [
        &b"(stale info)"[..],
        b"(fetch first)",
        b"(non-fast-forward)",
        b"cannot lock ref",
        b"reference already exists",
    ]
    .iter()
    .any(|needle| contains(stdout, needle))
    {
        return Ok(PushOutcome::Moved);
    }
    if contains(stdout, b"without `workflow` scope")
        || contains(stdout, b"without `workflows` permission")
    {
        return Ok(PushOutcome::WorkflowsRefused);
    }
    if contains(stdout, b"[remote rejected]") || contains(stdout, b"[rejected]") {
        return Ok(PushOutcome::Rejected);
    }
    let stderr = &outcome.stderr;
    if [
        &b"Authentication failed"[..],
        b"could not read Username",
        b"could not read Password",
        b"terminal prompts disabled",
        b"returned error: 401",
        b"returned error: 403",
        b"returned error: 404",
        b"Repository not found",
        b"repository not found",
        b"Permission to ",
    ]
    .iter()
    .any(|needle| contains(stderr, needle))
    {
        return Ok(PushOutcome::Unauthorized);
    }
    if is_remote_unavailable(stderr) {
        return Err(GitError::RemoteUnavailable);
    }
    Err(command_failure(
        GitOperation::Push,
        outcome.termination,
        stderr,
    ))
}
