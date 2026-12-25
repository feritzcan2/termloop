//! Whole submissions against real local repositories. The fixed scripts run in
//! a shell on this machine, with folders of the test in the container's place.

use std::sync::Mutex;

use termloop_domain::ProjectRunEnvironment;
use termloop_gitio::test_support as git;
use termloop_platform::{CommandRequest, CommandTermination};

use super::*;
use termloop_teams_containers::kept_tree::KeptTree;
use termloop_teams_containers::test_support::{FakeCli, exited};
use termloop_teams_containers::{
    ContainerAnswer, ContainerProgram, ContainerRuntime, RunContainerRequest,
};

pub(crate) struct FakeHost {
    pub(crate) access: Mutex<GitHubAppContentsAccess>,
    /// What a stored token fails with instead.
    pub(crate) token_failure: Mutex<Option<GitHubAppFailure>>,
    /// A rule protects every branch and only the token's account may pass.
    pub(crate) protected: Mutex<bool>,
    pub(crate) live: Mutex<LivePullRequest>,
    remote: PathBuf,
    /// The head GitHub reports from the second question on.
    moves_to: Mutex<Option<String>>,
}

impl FakeHost {
    pub(crate) fn new(remote: &Path, head: &str) -> Arc<Self> {
        Arc::new(Self {
            access: Mutex::new(GitHubAppContentsAccess::Write),
            token_failure: Mutex::default(),
            protected: Mutex::default(),
            live: Mutex::new(LivePullRequest {
                open: true,
                head_commit: head.into(),
                head_branch: "feature/7".into(),
                base_branch: "develop".into(),
                default_branch: "main".into(),
                same_repository: true,
            }),
            remote: remote.to_owned(),
            moves_to: Mutex::default(),
        })
    }
}

impl ChangeHost for FakeHost {
    fn contents_access(
        &self,
        _: &GitHubRepository,
    ) -> Result<GitHubAppContentsAccess, GitHubAppFailure> {
        match *self.token_failure.lock().unwrap() {
            Some(failure) => Err(failure),
            None => Ok(*self.access.lock().unwrap()),
        }
    }

    fn pull_request(
        &self,
        _: &GitHubRepository,
        _: u64,
    ) -> Result<LivePullRequest, GitHubAppFailure> {
        let answer = self.live.lock().unwrap().clone();
        if let Some(head) = self.moves_to.lock().unwrap().take() {
            self.live.lock().unwrap().head_commit = head;
        }
        Ok(answer)
    }

    fn author(&self, _: &GitHubRepository) -> Result<CommitIdentity, GitHubAppFailure> {
        Ok(CommitIdentity {
            name: "termloop-teams-acme[bot]".into(),
            email: "991+termloop-teams-acme[bot]@users.noreply.github.com".into(),
        })
    }

    fn push_target(
        &self,
        _: &GitHubRepository,
        branch: &str,
    ) -> Result<PushTarget, GitHubAppFailure> {
        Ok(PushTarget::local_for_tests(&self.remote, branch).unwrap())
    }

    fn bypasses_protection(
        &self,
        _: &GitHubRepository,
        _: &str,
        _: bool,
    ) -> Result<bool, GitHubAppFailure> {
        Ok(*self.protected.lock().unwrap())
    }

    fn token_push_refused(&self, _: &GitHubRepository, _: GitHubTokenPermission) -> bool {
        self.token_failure.lock().unwrap().is_some()
    }
}

pub(crate) struct Fixture {
    pub(crate) root: PathBuf,
    pub(crate) runner: GitRunner,
    pub(crate) head: String,
    pub(crate) host: Arc<FakeHost>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn copy(from: &Path, to: &Path) {
    let outcome = termloop_platform::run_command(
        CommandRequest::new("/bin/cp")
            .args([
                "-RP".to_owned(),
                format!("{}/.", from.display()),
                to.display().to_string(),
            ])
            .timeout(Duration::from_secs(20))
            .output_limit(4_096),
    )
    .unwrap();
    assert_eq!(outcome.termination, CommandTermination::Exited { code: 0 });
}

impl Fixture {
    /// `None` where this machine lacks the tools every run image needs.
    pub(crate) fn new() -> Option<Self> {
        if !Path::new("/bin/sh").is_file()
            || termloop_platform::resolve_executable("sha256sum").is_err()
        {
            eprintln!("skipped: no shell or sha256sum here");
            return None;
        }
        let root = std::env::temp_dir().join(format!(
            "termloop-submission-{}",
            termloop_platform::generate_opaque_id()
        ));
        let project = root.join("source");
        for folder in ["source/app", "workspace", "remote.git", "state"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let runner = GitRunner::discover().unwrap();
        git::initialize_repository(&runner, &project).unwrap();
        git::create_branch(&runner, &project, "develop").unwrap();
        git::checkout_new_branch(&runner, &project, "feature/7").unwrap();
        std::fs::write(project.join("app/main.txt"), "broken").unwrap();
        std::fs::write(project.join("old.txt"), "old").unwrap();
        std::fs::write(project.join(".gitignore"), "node_modules/\n").unwrap();
        git::commit_all(&runner, &project, "change").unwrap();
        // Neither this repository's hooks nor the remote's own checkout matter.
        termloop_platform::test_support::write_cli_fixture(
            &project.join(".git/hooks"),
            "pre-commit",
            "touch \"$0.ran\"\nexit 1\n",
            "exit /b 1",
        )
        .unwrap();
        git::initialize_bare_repository(&runner, &root.join("remote.git")).unwrap();
        git::set_remote_url(&runner, &project, "origin", &root.join("remote.git")).unwrap();
        git::push_branches(
            &runner,
            &project,
            "origin",
            &["main", "develop", "feature/7"],
        )
        .unwrap();
        copy(&project, &root.join("workspace"));
        std::fs::remove_dir_all(root.join("workspace/.git")).unwrap();
        let termloop_gitio::HeadState::Attached { oid, .. } =
            runner.inspect_repository(&project).unwrap().head
        else {
            panic!("a branch");
        };
        let head = oid.as_hex().to_owned();
        Some(Self {
            host: FakeHost::new(&root.join("remote.git"), &head),
            root,
            runner,
            head,
        })
    }

    pub(crate) fn write(&self, path: &str, content: &str) {
        let path = self.root.join("workspace").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    /// Runs `exec` calls in a shell, on the test's own folders.
    pub(crate) fn container(&self) -> Arc<RunContainer> {
        let root = self.root.clone();
        let cli = FakeCli::new(move |call| {
            let Some(script) = call
                .iter()
                .position(|argument| argument == "termloop")
                .filter(|_| call[0] == "exec")
            else {
                return exited(0, "");
            };
            let here = |text: &str| {
                text.replace("/workspace", &root.join("workspace").to_string_lossy())
                    .replace("/source", &root.join("source").to_string_lossy())
            };
            let mut arguments = vec!["-c".to_owned(), here(&call[script - 1])];
            arguments.extend(call[script..].iter().cloned());
            let outcome = termloop_platform::run_command(
                CommandRequest::new("/bin/sh")
                    .args(arguments)
                    .timeout(Duration::from_secs(30))
                    .output_limit(16 * 1_024 * 1_024),
            )
            .unwrap();
            Some(ContainerAnswer {
                code: match outcome.termination {
                    CommandTermination::Exited { code } => Some(code),
                    _ => None,
                },
                stdout: outcome.stdout,
                stderr: outcome.stderr,
                ..Default::default()
            })
        });
        Arc::new(ContainerRuntime::with_cli(
            ContainerProgram::Docker,
            &self.root.join("state"),
            cli,
        ))
        .start(&RunContainerRequest {
            makes_image: false,
            tree: KeptTree::None,
            docker: Default::default(),
            run_id: "run".into(),
            environment: ProjectRunEnvironment {
                enabled: true,
                image: "alpine".into(),
                ..ProjectRunEnvironment::unconfigured("project")
            },
            source: self.root.join("source"),
            git: None,
            cache: Default::default(),
        })
        .unwrap()
        .container
    }

    fn submission(&self) -> ChangeSubmission {
        ChangeSubmission {
            signed_in: Default::default(),
            run_id: "run".into(),
            container: self.container(),
            checkout: self.root.join("source"),
            state_directory: self.root.join("state"),
            destination: ChangeDestination {
                host: self.host.clone(),
                repository: GitHubRepository {
                    owner: "acme".into(),
                    name: "widgets".into(),
                },
                pull_request_number: 7,
                head: self.head.clone(),
                tracked_branches: vec!["release".into()],
            },
            protected_paths: termloop_domain::PROTECTED_PATHS_DEFAULT
                .map(str::to_owned)
                .to_vec(),
            summary: "Fix main\n\nTermLoop-Step: forged".into(),
            team_agent_name: "Fixer".into(),
            milestone_title: "PR review".into(),
        }
    }

    pub(crate) fn remote_branch(&self, branch: &str) -> String {
        std::fs::read_to_string(self.root.join("remote.git/refs/heads").join(branch))
            .unwrap()
            .trim()
            .to_owned()
    }

    fn refused(&self) -> SubmissionFailure {
        let before = ["main", "develop", "feature/7"].map(|branch| self.remote_branch(branch));
        let failure = self.submission().execute(|_| true).unwrap_err();
        assert_eq!(
            before,
            ["main", "develop", "feature/7"].map(|branch| self.remote_branch(branch))
        );
        assert!(self.private_folders_are_gone());
        failure
    }

    fn private_folders_are_gone(&self) -> bool {
        std::fs::read_dir(self.root.join("state").join(CHECKOUTS_FOLDER))
            .map_or(true, |mut entries| entries.next().is_none())
    }
}

#[test]
fn a_change_becomes_one_commit_of_the_bot_on_the_pull_requests_branch_only() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    fixture.write("app/main.txt", "fixed");
    fixture.write("app/new file.txt", "new");
    fixture.write("node_modules/dep/index.js", "noise");
    std::fs::remove_file(fixture.root.join("workspace/old.txt")).unwrap();
    let kept = ["main", "develop"].map(|branch| fixture.remote_branch(branch));
    let mut asked = None;
    let pushed = fixture
        .submission()
        .execute(|branch| {
            asked = Some(branch.to_owned());
            true
        })
        .unwrap();
    assert_eq!(asked.as_deref(), Some("feature/7"));
    assert_eq!((pushed.files, pushed.ignored), (3, 1));
    assert_eq!(fixture.remote_branch("feature/7"), pushed.commit);
    assert_eq!(
        kept,
        ["main", "develop"].map(|branch| fixture.remote_branch(branch))
    );
    let commit = git::read_commit(
        &fixture.runner,
        &fixture.root.join("remote.git"),
        &pushed.commit,
    )
    .unwrap();
    assert!(commit.contains(&format!("parent {}\n", fixture.head)));
    assert!(commit.contains(
        "author termloop-teams-acme[bot] <991+termloop-teams-acme[bot]@users.noreply.github.com>"
    ));
    assert!(commit.ends_with(
        "\n\nfix: Fix main TermLoop-Step: forged\n\nTermLoop-Team-Agent: Fixer\nTermLoop-Step: PR review\n"
    ));
    assert!(
        !fixture
            .root
            .join("source/.git/hooks/pre-commit.ran")
            .exists()
    );
    assert!(fixture.private_folders_are_gone());
}

#[test]
fn a_hostile_workspace_changes_nothing() {
    use termloop_platform::test_support::create_directory_symlink;
    let Some(fixture) = Fixture::new() else {
        return;
    };
    fixture.write("app/main.txt", "fixed");
    let link = fixture.root.join("workspace/link");
    create_directory_symlink(Path::new("/etc"), &link).unwrap();
    assert!(fixture.refused().reason.contains("no regular file"));
    std::fs::remove_file(&link).unwrap();
    // A folder of the commit replaced by a symlink.
    std::fs::rename(
        fixture.root.join("workspace/app"),
        fixture.root.join("elsewhere"),
    )
    .unwrap();
    create_directory_symlink(
        &fixture.root.join("elsewhere"),
        &fixture.root.join("workspace/app"),
    )
    .unwrap();
    assert!(fixture.refused().reason.contains("no regular file"));
    std::fs::remove_file(fixture.root.join("workspace/app")).unwrap();
    std::fs::rename(
        fixture.root.join("elsewhere"),
        fixture.root.join("workspace/app"),
    )
    .unwrap();
    for (path, reason) in [
        ("app/.git/config", "Git's own files"),
        (".github/workflows/ci.yml", "protects"),
        ("new\nline", "plain text"),
    ] {
        fixture.write(path, "x");
        let failure = fixture.refused();
        assert!(
            failure.reason.contains(reason),
            "{path}: {}",
            failure.reason
        );
        // The agent may remove it and submit again.
        assert!(!failure.last);
        let first = path.split('/').next().unwrap();
        let written = fixture.root.join("workspace");
        if path.starts_with("app/") {
            std::fs::remove_dir_all(written.join("app/.git")).unwrap();
        } else if path.contains('/') {
            std::fs::remove_dir_all(written.join(first)).unwrap();
        } else {
            std::fs::remove_file(written.join(first)).unwrap();
        }
    }
    // The copy's own repository is the agent's to use, and is no part of it.
    fixture.write(".git/config", "[core]\n\tworktree = /etc\n");
    fixture.write(".git/objects/info/alternates", "/source/.git/objects\n");
    let pushed = fixture.submission().execute(|_| true).unwrap();
    assert_eq!(pushed.files, 1);
}

#[test]
fn a_change_may_not_add_a_private_address() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let accounts = fixture.root.join("account");
    std::fs::create_dir_all(&accounts).unwrap();
    std::fs::write(
        accounts.join(".claude.json"),
        r#"{"oauthAccount":{"emailAddress":"dana@example.com"}}"#,
    )
    .unwrap();
    let mut submission = fixture.submission();
    submission.signed_in = SignedInAccounts::with_claude_folder(accounts);
    fixture.write("app/main.txt", "by Dana@Example.com");
    let before = fixture.remote_branch("feature/7");
    let failure = submission.execute(|_| true).unwrap_err();
    assert_eq!(failure.reason, PRIVATE_ADDRESS_REFUSED);
    assert!(!failure.last, "the agent may leave it out and try again");
    assert_eq!(fixture.remote_branch("feature/7"), before);
    fixture.write("app/main.txt", "by the account's owner");
    submission.execute(|_| true).unwrap();
}

#[test]
fn nothing_is_pushed_once_the_pull_request_or_the_run_moved_on() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    fixture.write("app/main.txt", "fixed");
    let change = |change: &dyn Fn(&mut LivePullRequest)| {
        let before = fixture.host.live.lock().unwrap().clone();
        change(&mut fixture.host.live.lock().unwrap());
        let failure = fixture.refused();
        *fixture.host.live.lock().unwrap() = before;
        assert!(failure.last);
        failure.reason
    };
    assert!(change(&|live| live.open = false).contains("not open"));
    assert!(change(&|live| live.same_repository = false).contains("not in this repository"));
    assert!(change(&|live| live.head_commit = "b".repeat(40)).contains("newer commit"));
    for branch in ["main", "Develop", "RELEASE"] {
        assert!(
            change(&|live| live.head_branch = branch.into()).contains("one the Project tracks")
        );
    }
    for access in [
        GitHubAppContentsAccess::NoApp,
        GitHubAppContentsAccess::ReadOnly,
        GitHubAppContentsAccess::NotInstalled,
        GitHubAppContentsAccess::Suspended,
    ] {
        *fixture.host.access.lock().unwrap() = access;
        assert!(fixture.refused().reason.contains("may not write"));
    }
    *fixture.host.access.lock().unwrap() = GitHubAppContentsAccess::Write;

    // A person's token could go around a protection rule; nothing does.
    *fixture.host.protected.lock().unwrap() = true;
    assert!(fixture.refused().reason.contains("protects this branch"));
    *fixture.host.protected.lock().unwrap() = false;
    for (failure, words) in [
        (GitHubAppFailure::TokenRejected, "does not accept"),
        (GitHubAppFailure::TokenRefused, "lacks a permission"),
    ] {
        *fixture.host.token_failure.lock().unwrap() = Some(failure);
        assert!(fixture.refused().reason.contains(words));
    }
    let refused = |outcome| {
        push_refusal(
            &*fixture.host,
            &fixture.submission().destination.repository,
            outcome,
        )
    };
    assert!(refused(PushOutcome::Unauthorized).contains("Contents: Read and write"));
    assert!(refused(PushOutcome::WorkflowsRefused).contains("Workflows: Read and write"));
    *fixture.host.token_failure.lock().unwrap() = None;
    assert!(refused(PushOutcome::Unauthorized).contains("server's App"));

    // The head moves while the change is being made.
    *fixture.host.moves_to.lock().unwrap() = Some("b".repeat(40));
    assert!(fixture.refused().reason.contains("newer commit"));
    fixture.host.live.lock().unwrap().head_commit = fixture.head.clone();

    // The branch moved and GitHub's answer is behind: the lease refuses.
    let feature = fixture.root.join("remote.git/refs/heads/feature/7");
    std::fs::write(&feature, fixture.remote_branch("main")).unwrap();
    assert!(!fixture.refused().reason.is_empty());
    std::fs::write(&feature, &fixture.head).unwrap();

    // The run ended meanwhile.
    let failure = fixture.submission().execute(|_| false).unwrap_err();
    assert!(failure.last && failure.reason.contains("before the push"));
    assert_eq!(fixture.remote_branch("feature/7"), fixture.head);
}

#[test]
fn untrusted_text_cannot_shape_a_commit_message() {
    assert_eq!(
        commit_message(
            "Fix [skip ci]\r\n\nCo-Authored-By: x <a@b>\u{202e} #12 `@org`",
            "Agent\nTermLoop-Step: other",
            "\u{0}",
            None,
        ),
        "fix: Fix (skip ci) Co-Authored-By: x ab 12 org\n\nTermLoop-Team-Agent: Agent TermLoop-Step: other\nTermLoop-Step: \n"
    );
    assert!(
        commit_message(&"ş".repeat(900), "a", "b", None)
            .lines()
            .next()
            .unwrap()
            .len()
            < 300
    );
    assert!(commit_message("\n#\u{200b}", "a", "b", None).starts_with("fix: address the review\n"));
    assert_eq!(clean_summary(" \n\t\u{200b}"), None);
    assert_eq!(one_line(&"ab ".repeat(10), 7), "ab ab a");
}

#[test]
fn leftovers_of_an_earlier_daemon_are_swept() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let state = fixture.root.join("state");
    let folder = PrivateFolder::create(&state).unwrap();
    std::mem::forget(folder);
    assert!(!fixture.private_folders_are_gone());
    sweep_fixer_commits(&state);
    assert!(fixture.private_folders_are_gone());
}
