//! Adds a github.com repository as a Project without the caller naming a
//! path: the daemon clones it under its own managed directory and registers
//! the checkout.
//!
//! Plan under the core lock (validate the name, snapshot the Projects),
//! execute outside it (clone into a staging directory, then move it into
//! place), re-lock and register. A failed or interrupted clone never leaves a
//! checkout in the managed tree or a Project behind: the clone lands in
//! `.staging/` first, the next clone clears that directory, and the caller
//! discards the checkout when registration is refused.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use termloop_domain::ProjectRecord;
use termloop_gitio::{CLONE_GIT_DEADLINE, CloneSource, GitError, GitRunner};
use termloop_providers::{
    GITHUB_APP_REQUEST_TIMEOUT, GitHubActor, GitHubAppConnection, GitHubAppFailure,
    GitHubRepository,
};
use uuid::Uuid;

use crate::companion_integrations::repository_pull_requests::observe_project_github_repository;
use crate::github_app::git_access::read_credential;
use crate::{CoreError, CoreRuntime, json_error, required_string, store_error};

/// The daemon-managed directory (under its state directory) that holds every
/// repository cloned this way, as `<owner>/<name>`.
pub const MANAGED_REPOSITORIES_DIRECTORY: &str = "teams-repositories";
const STAGING_DIRECTORY: &str = ".staging";
const INPUT_MAX_CHARS: usize = 256;
const OWNER_MAX_CHARS: usize = 39;
const NAME_MAX_CHARS: usize = 100;

/// One github.com repository, validated to GitHub's own owner and name
/// grammar. Nothing else (other hosts, ssh, `file:`, credentials, paths,
/// options) ever reaches Git.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubRepositoryName {
    owner: String,
    name: String,
}

const INPUT_HINT: &str =
    "enter a github.com repository as owner/name or https://github.com/owner/name";

impl GitHubRepositoryName {
    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        let refuse =
            |detail: &str| CoreError::InvalidParams(format!("repository: {detail}; {INPUT_HINT}"));
        let value = raw.trim();
        if value.is_empty() || value.chars().count() > INPUT_MAX_CHARS {
            return Err(refuse("empty or too long"));
        }
        if !value.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(refuse(
                "only plain ASCII letters, digits and - _ . / are allowed",
            ));
        }
        let path = if value.len() >= 19 && value[..19].eq_ignore_ascii_case("https://github.com/") {
            &value[19..]
        } else if value.contains("://") || value.contains(':') || value.contains('@') {
            return Err(refuse(
                "only https://github.com/ addresses are supported (no other host, ssh, file or credentials)",
            ));
        } else {
            value
        };
        let path = path.strip_suffix('/').unwrap_or(path);
        let path = path
            .strip_suffix(".git")
            .or_else(|| path.strip_suffix(".GIT"))
            .unwrap_or(path);
        let mut segments = path.split('/');
        let (Some(owner), Some(name), None) = (segments.next(), segments.next(), segments.next())
        else {
            return Err(refuse("expected exactly one owner and one repository name"));
        };
        if !valid_owner(owner) {
            return Err(refuse(
                "the owner must be 1 to 39 letters, digits or single hyphens, not starting or ending with a hyphen",
            ));
        }
        if !valid_name(name) {
            return Err(refuse(
                "the repository name must be 1 to 100 letters, digits, '-', '_' or '.', not starting with '-' or '.'",
            ));
        }
        Ok(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn https_url(&self) -> String {
        format!("https://github.com/{}/{}.git", self.owner, self.name)
    }

    /// `<owner>/<name>` in lower case: GitHub names are case-insensitive, so
    /// two spellings of one repository share one checkout.
    fn relative_directory(&self) -> PathBuf {
        PathBuf::from(self.owner.to_ascii_lowercase()).join(self.name.to_ascii_lowercase())
    }

    fn same_repository(&self, owner: &str, name: &str) -> bool {
        self.owner.eq_ignore_ascii_case(owner) && self.name.eq_ignore_ascii_case(name)
    }
}

pub(crate) fn valid_owner(owner: &str) -> bool {
    !owner.is_empty()
        && owner.len() <= OWNER_MAX_CHARS
        && !owner.starts_with('-')
        && !owner.ends_with('-')
        && !owner.contains("--")
        && owner
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_MAX_CHARS
        && !name.starts_with('-')
        && !name.starts_with('.')
        && !name.to_ascii_lowercase().ends_with(".git")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// Why the daemon would not add the repository. Each message is fixed copy
/// written for the admin; none carries Git's output or a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectCloneRefusal {
    /// Another repository is being cloned right now.
    Busy,
    /// The managed checkout already exists but is no Project.
    AlreadyCloned {
        path: String,
    },
    /// The repository already is this Project.
    AlreadyProject {
        project_name: String,
    },
    /// GitHub has no such repository, or this server's Git may not read it.
    NotFoundOrPrivate {
        repository: String,
    },
    /// The access token stored for the owner may not read it.
    TokenCannotRead {
        repository: String,
    },
    /// GitHub no longer accepts the access token stored for the owner.
    TokenRejected {
        owner: String,
    },
    /// The server's GitHub App is responsible for it and may not read it.
    AppRefused {
        repository: String,
    },
    Unreachable,
    TimedOut,
    GitUnavailable,
    StorageFailed,
    Failed,
}

impl std::fmt::Display for ProjectCloneRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => formatter.write_str(
                "another repository is being cloned on this server; try again when it finishes",
            ),
            Self::AlreadyCloned { path } => write!(
                formatter,
                "this repository is already cloned on the server at {path}, but no Project uses it (an earlier Project was removed, or a clone was interrupted). Remove that directory on the server to add it again"
            ),
            Self::AlreadyProject { project_name } => write!(
                formatter,
                "this repository is already the Project \"{project_name}\""
            ),
            Self::NotFoundOrPrivate { repository } => write!(
                formatter,
                "GitHub has no repository {repository}, or it is private and this server cannot read it. For a private repository, connect GitHub here with the GitHub App or an access token, or sign in on the server as the OS user the daemon runs as: gh auth login, then gh auth setup-git (Git then uses that sign-in); check with gh auth status"
            ),
            Self::TokenCannotRead { repository } => write!(
                formatter,
                "GitHub has no repository {repository}, or the access token stored for its owner cannot read it. On GitHub, select the repository for the token and give it \"Contents\", at least read-only (read and write only if agents should push). An organization may have to approve the token before it sees private repositories. You can also add another token"
            ),
            Self::TokenRejected { owner } => write!(
                formatter,
                "GitHub does not accept the access token stored for {owner}, or it expired. Replace it"
            ),
            Self::AppRefused { repository } => write!(
                formatter,
                "GitHub did not let this server's GitHub App read {repository}. Check the App and its installation on the dashboard's GitHub page"
            ),
            Self::Unreachable => formatter.write_str(
                "github.com could not be reached from the server; check its network and try again",
            ),
            Self::TimedOut => write!(
                formatter,
                "cloning took longer than {} minutes and was stopped; nothing was kept",
                CLONE_GIT_DEADLINE.as_secs() / 60
            ),
            Self::GitUnavailable => formatter
                .write_str("Git is not installed on the server (or not on the daemon's PATH)"),
            Self::StorageFailed => formatter.write_str(
                "the server could not prepare its repository directory; nothing was kept",
            ),
            Self::Failed => formatter.write_str("cloning failed; nothing was kept"),
        }
    }
}

/// The clone, planned under the core lock and run outside it.
pub struct GitHubProjectClonePlan {
    repository: GitHubRepositoryName,
    source: CloneSource,
    managed_root: PathBuf,
    projects: Vec<(String, PathBuf)>,
    timeout: Duration,
    github: Option<GitHubAppConnection>,
}

/// A finished checkout in its final place, not yet a Project.
#[derive(Debug)]
pub struct ClonedGitHubProject {
    name: String,
    folder_path: String,
}

impl CoreRuntime {
    /// Validates the repository and snapshots the Projects; touches nothing.
    pub fn plan_github_project_clone(
        &self,
        params: Value,
        state_directory: &Path,
    ) -> Result<GitHubProjectClonePlan, CoreError> {
        let repository = GitHubRepositoryName::parse(&required_string(&params, "repository")?)?;
        let source = CloneSource::https(&repository.https_url())
            .map_err(|_| CoreError::InvalidParams(format!("repository: {INPUT_HINT}")))?;
        Ok(GitHubProjectClonePlan {
            repository,
            source,
            managed_root: state_directory.join(MANAGED_REPOSITORIES_DIRECTORY),
            projects: self
                .store
                .projects()
                .iter()
                .map(|project| (project.name.clone(), PathBuf::from(&project.folder_path)))
                .collect(),
            timeout: CLONE_GIT_DEADLINE,
            github: self.github_app_connection(),
        })
    }

    /// Registers a finished checkout as a Project, unless one appeared for
    /// it meanwhile. On refusal the caller discards the checkout.
    pub fn complete_github_project_clone(
        &mut self,
        cloned: &ClonedGitHubProject,
    ) -> Result<Value, CoreError> {
        if let Some(project) = self
            .store
            .projects()
            .iter()
            .find(|project| project.folder_path == cloned.folder_path)
        {
            return Err(CoreError::ProjectCloneRefused(
                ProjectCloneRefusal::AlreadyProject {
                    project_name: project.name.clone(),
                },
            ));
        }
        let project = ProjectRecord {
            id: Uuid::new_v4().to_string(),
            name: cloned.name.clone(),
            folder_path: cloned.folder_path.clone(),
        };
        self.store
            .insert_project(&self.write_authority, project.clone())
            .map_err(store_error)?;
        serde_json::to_value(project).map_err(json_error)
    }
}

impl GitHubProjectClonePlan {
    #[cfg(test)]
    pub(crate) fn with_source(mut self, source: CloneSource, timeout: Duration) -> Self {
        self.source = source;
        self.timeout = timeout;
        self
    }

    /// Blocking: runs Git and touches the filesystem. Never call under the
    /// core lock. The caller runs at most one at a time: it clears the
    /// staging directory any earlier, interrupted clone left behind.
    pub fn execute(self) -> Result<ClonedGitHubProject, CoreError> {
        let refuse = CoreError::ProjectCloneRefused;
        let storage = |_| refuse(ProjectCloneRefusal::StorageFailed);
        std::fs::create_dir_all(&self.managed_root).map_err(storage)?;
        let root = termloop_platform::canonical_existing_directory_path(&self.managed_root)
            .map_err(|_| refuse(ProjectCloneRefusal::StorageFailed))?;
        let staging = root.join(STAGING_DIRECTORY);
        if staging.symlink_metadata().is_ok() {
            std::fs::remove_dir_all(&staging).map_err(storage)?;
        }
        let destination = root.join(self.repository.relative_directory());
        let destination_text = destination
            .to_str()
            .ok_or(refuse(ProjectCloneRefusal::StorageFailed))?
            .to_owned();
        if let Some(project_name) = self.existing_project(&destination) {
            return Err(refuse(ProjectCloneRefusal::AlreadyProject { project_name }));
        }
        if destination.symlink_metadata().is_ok() {
            return Err(refuse(ProjectCloneRefusal::AlreadyCloned {
                path: destination_text,
            }));
        }
        let runner = GitRunner::discover()
            .and_then(|runner| runner.with_single_command_deadline(self.timeout))
            .map_err(|error| refuse(clone_refusal(&error, &self.repository)))?;
        let runner = runner.with_read_credential(
            read_credential(self.github.as_ref(), &self.github_repository())
                .map_err(|failure| refuse(self.credential_refusal(failure)))?,
        );
        std::fs::create_dir_all(&staging).map_err(storage)?;
        let work = staging.join(Uuid::new_v4().to_string());
        if let Err(error) = runner.clone_repository(&self.source, &work, self.timeout) {
            let _ = std::fs::remove_dir_all(&work);
            return Err(refuse(
                if runner.has_read_credential()
                    && matches!(error, GitError::RemoteRepositoryNotFound)
                {
                    self.credential_refusal(self.refused_as())
                } else {
                    clone_refusal(&error, &self.repository)
                },
            ));
        }
        let placed = destination
            .parent()
            .ok_or(std::io::Error::other("destination has no parent"))
            .and_then(std::fs::create_dir_all)
            .and_then(|()| {
                if destination.symlink_metadata().is_ok() {
                    Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists))
                } else {
                    std::fs::rename(&work, &destination)
                }
            });
        if placed.is_err() {
            let _ = std::fs::remove_dir_all(&work);
            return Err(refuse(ProjectCloneRefusal::StorageFailed));
        }
        Ok(ClonedGitHubProject {
            name: self.repository.name().to_owned(),
            folder_path: destination_text,
        })
    }

    fn github_repository(&self) -> GitHubRepository {
        GitHubRepository {
            owner: self.repository.owner.clone(),
            name: self.repository.name.clone(),
        }
    }

    /// Whose credential GitHub just refused.
    fn refused_as(&self) -> GitHubAppFailure {
        let actor = self
            .github
            .as_ref()
            .map(|github| github.actor(&self.github_repository(), GITHUB_APP_REQUEST_TIMEOUT));
        match actor {
            Some(Ok(GitHubActor::Token(_))) => GitHubAppFailure::TokenRefused,
            _ => GitHubAppFailure::Refused,
        }
    }

    fn credential_refusal(&self, failure: GitHubAppFailure) -> ProjectCloneRefusal {
        let repository = format!("{}/{}", self.repository.owner(), self.repository.name());
        match failure {
            GitHubAppFailure::TokenRefused => ProjectCloneRefusal::TokenCannotRead { repository },
            GitHubAppFailure::TokenRejected => ProjectCloneRefusal::TokenRejected {
                owner: self.repository.owner().to_owned(),
            },
            GitHubAppFailure::Refused | GitHubAppFailure::Unauthorized => {
                ProjectCloneRefusal::AppRefused { repository }
            }
            _ => ProjectCloneRefusal::Unreachable,
        }
    }

    /// A Project that already is this repository: by its folder, or by the
    /// GitHub repository its remotes name.
    fn existing_project(&self, destination: &Path) -> Option<String> {
        self.projects.iter().find_map(|(name, folder)| {
            let same_folder = folder == destination;
            let same_repository = same_folder
                || observe_project_github_repository(folder).is_ok_and(|repository| {
                    self.repository
                        .same_repository(&repository.owner, &repository.name)
                });
            same_repository.then(|| name.clone())
        })
    }
}

impl ClonedGitHubProject {
    /// Blocking: removes a checkout whose registration was refused.
    pub fn discard(self) {
        let _ = std::fs::remove_dir_all(&self.folder_path);
    }

    pub fn folder_path(&self) -> &str {
        &self.folder_path
    }
}

fn clone_refusal(error: &GitError, repository: &GitHubRepositoryName) -> ProjectCloneRefusal {
    match error {
        GitError::RemoteRepositoryNotFound => ProjectCloneRefusal::NotFoundOrPrivate {
            repository: format!("{}/{}", repository.owner(), repository.name()),
        },
        GitError::RemoteUnavailable => ProjectCloneRefusal::Unreachable,
        GitError::Timeout { .. } => ProjectCloneRefusal::TimedOut,
        GitError::GitUnavailable | GitError::UnsupportedVersion { .. } => {
            ProjectCloneRefusal::GitUnavailable
        }
        GitError::PathConflict | GitError::PermissionDenied { .. } => {
            ProjectCloneRefusal::StorageFailed
        }
        _ => ProjectCloneRefusal::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use termloop_store::Store;
    use termloop_terminal::TerminalService;

    #[test]
    fn accepts_owner_name_and_github_https_forms() {
        for (input, owner, name) in [
            ("octo/hello-world", "octo", "hello-world"),
            ("  octo/hello.world  ", "octo", "hello.world"),
            ("https://github.com/octo/repo", "octo", "repo"),
            ("https://github.com/octo/repo.git", "octo", "repo"),
            ("https://github.com/octo/repo/", "octo", "repo"),
            ("HTTPS://GitHub.com/Octo-Cat/Repo_1", "Octo-Cat", "Repo_1"),
            ("a/b", "a", "b"),
        ] {
            let parsed = GitHubRepositoryName::parse(input).unwrap();
            assert_eq!((parsed.owner(), parsed.name()), (owner, name), "{input}");
        }
        assert_eq!(
            GitHubRepositoryName::parse("octo/repo")
                .unwrap()
                .https_url(),
            "https://github.com/octo/repo.git"
        );
    }

    #[test]
    fn refuses_hostile_and_foreign_inputs() {
        let long_owner = format!("{}/repo", "a".repeat(40));
        let long_name = format!("octo/{}", "a".repeat(101));
        let long_input = format!("octo/{}", "a".repeat(300));
        for hostile in [
            "",
            "   ",
            "octo",
            "octo/",
            "/repo",
            "octo/repo/extra",
            "https://github.com/octo/repo/tree/main",
            "http://github.com/octo/repo",
            "https://gitlab.com/octo/repo",
            "https://github.com.evil.com/octo/repo",
            "https://github.com@evil.com/octo/repo",
            "https://token@github.com/octo/repo",
            "https://user:pass@github.com/octo/repo",
            "git@github.com:octo/repo.git",
            "ssh://git@github.com/octo/repo.git",
            "file:///etc/passwd",
            "file://octo/repo",
            "ext::sh -c id",
            "-octo/repo",
            "octo-/repo",
            "oc--to/repo",
            "octo/-repo",
            "octo/--upload-pack=touch",
            "octo/.repo",
            "../repo",
            "octo/..",
            "octo/.",
            "./octo",
            "octo/re po",
            "octo/re\npo",
            "octo/repo\u{1b}[2J",
            "octo/repo\u{0}",
            "octo/rëpo",
            "octo/repo?x=1",
            "octo/repo#main",
            "octo\\repo",
            "octo/repo.git.git",
            "C:/repo",
            long_owner.as_str(),
            long_name.as_str(),
            long_input.as_str(),
        ] {
            assert!(
                matches!(
                    GitHubRepositoryName::parse(hostile),
                    Err(CoreError::InvalidParams(_))
                ),
                "accepted {hostile:?}"
            );
        }
    }

    #[test]
    fn refusal_copy_never_echoes_git_output() {
        let repository = GitHubRepositoryName::parse("octo/repo").unwrap();
        let message = ProjectCloneRefusal::NotFoundOrPrivate {
            repository: "octo/repo".into(),
        }
        .to_string();
        assert!(message.contains("gh auth setup-git"), "{message}");
        assert_eq!(
            clone_refusal(&GitError::RemoteUnavailable, &repository),
            ProjectCloneRefusal::Unreachable
        );
        assert_eq!(
            clone_refusal(
                &GitError::Timeout {
                    operation: termloop_gitio::GitOperation::Clone
                },
                &repository
            ),
            ProjectCloneRefusal::TimedOut
        );
    }

    struct Fixture {
        directory: PathBuf,
        runtime: CoreRuntime,
        upstream: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let directory =
                std::env::temp_dir().join(format!("termloop-core-clone-{}", Uuid::new_v4()));
            let upstream = directory.join("upstream.git");
            let work = directory.join("work");
            std::fs::create_dir_all(&upstream).unwrap();
            std::fs::create_dir_all(&work).unwrap();
            let runner = GitRunner::discover().unwrap();
            termloop_gitio::test_support::initialize_bare_repository(&runner, &upstream).unwrap();
            termloop_gitio::test_support::initialize_repository(&runner, &work).unwrap();
            termloop_gitio::test_support::create_branch(&runner, &work, "development").unwrap();
            termloop_gitio::test_support::create_branch(&runner, &work, "master").unwrap();
            termloop_gitio::test_support::set_remote_url(&runner, &work, "origin", &upstream)
                .unwrap();
            termloop_gitio::test_support::push_branches(
                &runner,
                &work,
                "origin",
                &["main", "development", "master"],
            )
            .unwrap();
            let store = Store::open(directory.join("state.json")).unwrap();
            let runtime = CoreRuntime::new(
                store,
                termloop_store::issue_core_write_authority_for_composition(),
                TerminalService::default(),
                1,
            )
            .unwrap();
            Self {
                directory,
                runtime,
                upstream,
            }
        }

        fn state(&self) -> PathBuf {
            self.directory.join("daemon-state")
        }

        fn plan(&self, repository: &str) -> GitHubProjectClonePlan {
            self.runtime
                .plan_github_project_clone(json!({ "repository": repository }), &self.state())
                .unwrap()
                .with_source(
                    CloneSource::local_for_tests(&self.upstream),
                    Duration::from_secs(60),
                )
        }

        fn managed_entries(&self) -> Vec<String> {
            let root = self.state().join(MANAGED_REPOSITORIES_DIRECTORY);
            let mut entries = Vec::new();
            for owner in std::fs::read_dir(&root).into_iter().flatten().flatten() {
                let owner_name = owner.file_name().to_string_lossy().into_owned();
                for entry in std::fs::read_dir(owner.path())
                    .into_iter()
                    .flatten()
                    .flatten()
                {
                    entries.push(format!(
                        "{owner_name}/{}",
                        entry.file_name().to_string_lossy()
                    ));
                }
            }
            entries.sort();
            entries
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    #[test]
    fn clones_under_the_managed_directory_and_registers_one_project() {
        let mut fixture = Fixture::new();
        let cloned = fixture
            .plan("https://github.com/Octo/Repo.git")
            .execute()
            .unwrap();
        let project = fixture
            .runtime
            .complete_github_project_clone(&cloned)
            .unwrap();
        assert_eq!(project["name"], "Repo");
        let folder = PathBuf::from(project["folder_path"].as_str().unwrap());
        assert!(
            folder.ends_with("teams-repositories/octo/repo"),
            "{folder:?}"
        );
        assert!(folder.join(".git").is_dir());
        assert_eq!(fixture.runtime.store.projects().len(), 1);

        let branches = fixture
            .runtime
            .plan_project_local_branch_list(project["id"].as_str().unwrap())
            .unwrap()
            .observe()
            .unwrap();
        let remote = branches["base_branches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|branch| branch["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert!(
            remote.contains(&"origin/development".to_owned()),
            "{remote:?}"
        );
        assert!(remote.contains(&"origin/master".to_owned()), "{remote:?}");

        // The same repository again, in any spelling, is refused and
        // leaves everything as it was.
        let again = fixture.plan("octo/repo").execute().unwrap_err();
        assert!(
            matches!(&again, CoreError::ProjectCloneRefused(ProjectCloneRefusal::AlreadyProject { project_name }) if project_name == "Repo"),
            "{again:?}"
        );
        assert_eq!(fixture.runtime.store.projects().len(), 1);
        assert_eq!(fixture.managed_entries(), vec!["octo/repo".to_owned()]);
    }

    #[test]
    fn an_existing_checkout_without_a_project_is_refused() {
        let fixture = Fixture::new();
        let leftover = fixture
            .state()
            .join(MANAGED_REPOSITORIES_DIRECTORY)
            .join("octo/repo");
        std::fs::create_dir_all(&leftover).unwrap();
        let error = fixture.plan("octo/repo").execute().unwrap_err();
        assert!(
            matches!(&error, CoreError::ProjectCloneRefused(ProjectCloneRefusal::AlreadyCloned { path }) if path.ends_with("octo/repo")),
            "{error:?}"
        );
        assert!(fixture.runtime.store.projects().is_empty());
    }

    #[test]
    fn a_failed_clone_leaves_no_directory_and_no_project() {
        let fixture = Fixture::new();
        // An interrupted earlier clone left a partial checkout in staging.
        let staging = fixture
            .state()
            .join(MANAGED_REPOSITORIES_DIRECTORY)
            .join(STAGING_DIRECTORY)
            .join("interrupted");
        std::fs::create_dir_all(staging.join(".git")).unwrap();

        let error = fixture
            .runtime
            .plan_github_project_clone(json!({ "repository": "octo/missing" }), &fixture.state())
            .unwrap()
            .with_source(
                CloneSource::local_for_tests(&fixture.directory.join("missing.git")),
                Duration::from_secs(60),
            )
            .execute()
            .unwrap_err();
        assert!(
            matches!(
                &error,
                CoreError::ProjectCloneRefused(ProjectCloneRefusal::NotFoundOrPrivate { .. })
            ),
            "{error:?}"
        );
        assert!(
            fixture.managed_entries().is_empty(),
            "{:?}",
            fixture.managed_entries()
        );
        let staging_root = fixture
            .state()
            .join(MANAGED_REPOSITORIES_DIRECTORY)
            .join(STAGING_DIRECTORY);
        assert_eq!(std::fs::read_dir(staging_root).unwrap().count(), 0);
        assert!(fixture.runtime.store.projects().is_empty());
    }

    #[test]
    fn a_refused_registration_discards_the_checkout() {
        let mut fixture = Fixture::new();
        let cloned = fixture.plan("octo/repo").execute().unwrap();
        // A Project for the same folder appeared while the clone ran.
        fixture
            .runtime
            .create_project(json!({ "name": "Raced", "folderPath": cloned.folder_path() }))
            .unwrap();
        let error = fixture
            .runtime
            .complete_github_project_clone(&cloned)
            .unwrap_err();
        assert!(matches!(
            error,
            CoreError::ProjectCloneRefused(ProjectCloneRefusal::AlreadyProject { .. })
        ));
        let folder = PathBuf::from(cloned.folder_path());
        cloned.discard();
        assert!(!folder.exists());
        assert_eq!(fixture.runtime.store.projects().len(), 1);
    }

    #[test]
    fn invalid_input_is_refused_before_anything_runs() {
        let fixture = Fixture::new();
        assert!(matches!(
            fixture.runtime.plan_github_project_clone(
                json!({ "repository": "git@github.com:octo/repo.git" }),
                &fixture.state()
            ),
            Err(CoreError::InvalidParams(_))
        ));
        assert!(!fixture.state().exists());
    }
}
