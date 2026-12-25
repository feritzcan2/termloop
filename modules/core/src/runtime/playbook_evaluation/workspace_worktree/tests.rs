use super::*;
use termloop_gitio::test_support;

pub(crate) struct Fixture {
    pub(crate) root: PathBuf,
    pub(crate) runner: GitRunner,
    pub(crate) upstream: PathBuf,
    project: PathBuf,
}

impl Fixture {
    /// A Project repository that knows nothing of its upstream's history yet.
    pub(crate) fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "termloop-evaluation-worktrees-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let root = termloop_platform::canonical_existing_directory_path(&root).unwrap();
        let runner = GitRunner::discover().unwrap();
        let (upstream, project) = (root.join("upstream"), root.join("project"));
        for repository in [&upstream, &project] {
            std::fs::create_dir_all(repository).unwrap();
            test_support::initialize_repository(&runner, repository).unwrap();
        }
        test_support::set_remote_url(&runner, &project, "origin", &upstream).unwrap();
        std::fs::write(project.join("stale.txt"), "the Project's own checkout\n").unwrap();
        std::fs::create_dir_all(root.join("state")).unwrap();
        Self {
            root,
            runner,
            upstream,
            project,
        }
    }

    pub(crate) fn commit(&self, file: &str, content: &str) -> String {
        std::fs::write(self.upstream.join(file), content).unwrap();
        test_support::commit_all(&self.runner, &self.upstream, file).unwrap();
        match self.runner.inspect_repository(&self.upstream).unwrap().head {
            termloop_gitio::HeadState::Attached { oid, .. }
            | termloop_gitio::HeadState::Detached { oid } => oid.as_hex().to_owned(),
            other => panic!("unexpected head: {other:?}"),
        }
    }

    /// Commits on a branch of its own and publishes it as pull request 7.
    pub(crate) fn pull_request(&self, branch: &str, content: &str) -> String {
        test_support::checkout_new_branch(&self.runner, &self.upstream, branch).unwrap();
        let head = self.commit("change.txt", content);
        test_support::update_ref(&self.runner, &self.upstream, "refs/pull/7/head", &head).unwrap();
        test_support::checkout(&self.runner, &self.upstream, "main").unwrap();
        head
    }

    pub(crate) fn pool(&self) -> EvaluationWorktrees {
        EvaluationWorktrees::new(&self.root.join("state"))
    }

    fn slot(&self, slot: usize) -> PathBuf {
        self.root
            .join("state")
            .join(EVALUATION_WORKTREES_DIRECTORY)
            .join("project-1")
            .join(format!("termloop-evaluation-{}", slot + 1))
    }

    pub(crate) fn request(&self, commit: EvaluationCommit) -> EvaluationWorkspaceRequest {
        EvaluationWorkspaceRequest {
            run_id: "run".into(),
            project_id: "project-1".into(),
            slot: 0,
            project_folder: self.project.clone(),
            repository: Some("acme/widgets".into()),
            pull_request_number: Some(7),
            commit,
            tracked_branches: vec!["main".into()],
            merged_as: None,
            target_branch: None,
            known_bases: Vec::new(),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn at_head(head: &str) -> EvaluationCommit {
    EvaluationCommit::PullRequestHead {
        head: Some(head.to_owned()),
    }
}

fn landed(commit: Option<&str>) -> EvaluationCommit {
    EvaluationCommit::Landed {
        branch: "main".into(),
        commit: commit.map(str::to_owned),
        change: None,
    }
}

fn read(directory: &str, file: &str) -> Option<String> {
    std::fs::read_to_string(Path::new(directory).join(file)).ok()
}

#[test]
fn a_lease_stands_at_the_pull_request_head_with_its_base() {
    let fixture = Fixture::new();
    let base = fixture.commit("app.txt", "one\n");
    let head = fixture.pull_request("feature", "change\n");
    fixture.commit("app.txt", "main moved on\n");
    let workspace = fixture
        .pool()
        .prepare(&fixture.request(at_head(&head)))
        .unwrap();
    assert_eq!(workspace.directory, fixture.slot(0).to_str().unwrap());
    assert_eq!(workspace.commit, head);
    assert_eq!(workspace.base_commit, Some(base));
    assert_eq!(
        read(&workspace.directory, "change.txt").as_deref(),
        Some("change\n")
    );
    assert_eq!(
        read(&workspace.directory, "app.txt").as_deref(),
        Some("one\n")
    );
    assert!(read(&workspace.directory, "stale.txt").is_none());
    // An unknown head is whatever the pull request points at now.
    let unknown = fixture
        .pool()
        .prepare(&fixture.request(EvaluationCommit::PullRequestHead { head: None }))
        .unwrap();
    assert_eq!(unknown.commit, head);
}

#[test]
fn a_lease_after_the_merge_stands_at_the_landed_commit_or_the_branch_tip() {
    let fixture = Fixture::new();
    let before = fixture.commit("app.txt", "one\n");
    let landing = fixture.commit("change.txt", "landed\n");
    let tip = fixture.commit("later.txt", "later\n");
    let workspace = fixture
        .pool()
        .prepare(&fixture.request(landed(Some(&landing))))
        .unwrap();
    assert_eq!(workspace.commit, landing);
    assert_eq!(workspace.base_commit, Some(before));
    assert!(read(&workspace.directory, "later.txt").is_none());
    let workspace = fixture
        .pool()
        .prepare(&fixture.request(landed(None)))
        .unwrap();
    assert_eq!(workspace.commit, tip);
    assert_eq!(workspace.base_commit, None);
    assert!(read(&workspace.directory, "later.txt").is_some());
}

#[test]
fn a_directly_merged_branch_has_a_base_only_when_its_last_step_brought_the_change() {
    let fixture = Fixture::new();
    let before = fixture.commit("app.txt", "one\n");
    let change = fixture.commit("change.txt", "landed\n");
    let later = fixture.commit("later.txt", "later\n");
    for (head, base) in [(&change, Some(before)), (&later, None)] {
        let workspace = fixture
            .pool()
            .prepare(&fixture.request(EvaluationCommit::Landed {
                branch: "main".into(),
                commit: Some(head.clone()),
                change: Some(change.clone()),
            }))
            .unwrap();
        assert_eq!(workspace.commit, *head);
        assert_eq!(workspace.base_commit, base);
    }
}

#[test]
fn a_reused_workspace_keeps_nothing_of_the_previous_lease_even_after_a_restart() {
    let fixture = Fixture::new();
    fixture.commit("app.txt", "one\n");
    let head = fixture.pull_request("feature", "first\n");
    let first = fixture
        .pool()
        .prepare(&fixture.request(at_head(&head)))
        .unwrap();
    let directory = Path::new(&first.directory);
    std::fs::write(directory.join("app.txt"), "edited\n").unwrap();
    std::fs::write(directory.join("leftover.log"), "left\n").unwrap();
    std::fs::create_dir_all(directory.join("target")).unwrap();
    std::fs::write(directory.join("target/out"), "left\n").unwrap();
    let landing = fixture.commit("other.txt", "other\n");
    // A new pool, as after a daemon restart, reuses the same directory.
    let second = fixture
        .pool()
        .prepare(&fixture.request(landed(Some(&landing))))
        .unwrap();
    assert_eq!(second.directory, first.directory);
    let mut names = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, [".git", "app.txt", "other.txt"]);
    assert_eq!(read(&second.directory, "app.txt").as_deref(), Some("one\n"));
    assert_eq!(
        std::fs::read_dir(fixture.slot(0).parent().unwrap())
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn a_damaged_workspace_is_made_again_without_touching_the_project() {
    let fixture = Fixture::new();
    fixture.commit("app.txt", "one\n");
    let head = fixture.pull_request("feature", "change\n");
    let request = fixture.request(at_head(&head));
    fixture.pool().prepare(&request).unwrap();
    std::fs::remove_file(fixture.slot(0).join(".git")).unwrap();
    std::fs::write(fixture.slot(0).join("junk"), "left\n").unwrap();
    let workspace = fixture.pool().prepare(&request).unwrap();
    assert!(read(&workspace.directory, "junk").is_none());
    assert_eq!(
        read(fixture.project.to_str().unwrap(), "stale.txt").as_deref(),
        Some("the Project's own checkout\n")
    );
}

#[test]
fn preparation_failures_are_typed_and_never_leave_the_pool() {
    let fixture = Fixture::new();
    fixture.commit("app.txt", "one\n");
    let head = fixture.pull_request("feature", "change\n");
    let missing = "a".repeat(40);
    assert_eq!(
        fixture.pool().prepare(&fixture.request(at_head(&missing))),
        Err(Failure::CommitMissing)
    );
    assert_eq!(
        fixture.pool().prepare(&EvaluationWorkspaceRequest {
            pull_request_number: Some(8),
            ..fixture.request(EvaluationCommit::PullRequestHead { head: None })
        }),
        Err(Failure::CommitMissing)
    );
    assert_eq!(
        fixture.pool().prepare(&EvaluationWorkspaceRequest {
            project_folder: fixture.root.join("state"),
            ..fixture.request(at_head(&head))
        }),
        Err(Failure::RepositoryUnavailable)
    );
    for project_id in ["", "..", ".", "a/b", "/tmp"] {
        assert_eq!(
            fixture.pool().prepare(&EvaluationWorkspaceRequest {
                project_id: project_id.into(),
                ..fixture.request(at_head(&head))
            }),
            Err(Failure::StorageFailed),
            "{project_id:?}"
        );
    }
    // A file in the slot's place is not a directory of ours to remove.
    std::fs::write(fixture.slot(0), "not a worktree").unwrap();
    assert_eq!(
        fixture.pool().prepare(&fixture.request(at_head(&head))),
        Err(Failure::StorageFailed)
    );
    assert!(fixture.slot(0).is_file());
    test_support::set_remote_url(
        &fixture.runner,
        &fixture.project,
        "origin",
        &fixture.root.join("gone"),
    )
    .unwrap();
    std::fs::remove_file(fixture.slot(0)).unwrap();
    let elsewhere = Fixture::new();
    elsewhere.commit("app.txt", "two\n");
    let unfetched = elsewhere.pull_request("feature", "another\n");
    assert_eq!(
        fixture
            .pool()
            .prepare(&fixture.request(at_head(&unfetched))),
        Err(Failure::RemoteUnavailable)
    );
}

#[test]
fn a_linked_slot_is_refused_and_its_target_kept() {
    let fixture = Fixture::new();
    fixture.commit("app.txt", "one\n");
    let head = fixture.pull_request("feature", "change\n");
    let precious = fixture.root.join("precious");
    std::fs::create_dir_all(&precious).unwrap();
    std::fs::write(precious.join("keep"), "keep").unwrap();
    std::fs::create_dir_all(fixture.slot(0).parent().unwrap()).unwrap();
    termloop_platform::test_support::create_directory_symlink(&precious, &fixture.slot(0)).unwrap();
    assert_eq!(
        fixture.pool().prepare(&fixture.request(at_head(&head))),
        Err(Failure::StorageFailed)
    );
    assert!(precious.join("keep").exists());
}

/// Both changes are read from the Project's own repository, each from the
/// commit it starts after, whether or not they have merged.
#[test]
fn a_comparison_stands_at_the_second_head_and_holds_the_first() {
    let fixture = Fixture::new();
    let base = fixture.commit("app.txt", "one\n");
    let git = |args: &[&str]| test_support::git(&fixture.runner, &fixture.upstream, args).unwrap();
    git(&["branch", "master"]);
    let first = fixture.pull_request("feature", "change\n");
    git(&["merge", "--no-ff", "-m", "Merge", "feature"]);
    let merged_as = String::from_utf8(git(&["rev-parse", "HEAD"])).unwrap();
    test_support::checkout(&fixture.runner, &fixture.upstream, "master").unwrap();
    let master = fixture.commit("only-master.txt", "older\n");
    test_support::checkout_new_branch(&fixture.runner, &fixture.upstream, "to-master").unwrap();
    let second = fixture.commit("change.txt", "change, adapted\n");
    test_support::update_ref(
        &fixture.runner,
        &fixture.upstream,
        "refs/pull/8/head",
        &second,
    )
    .unwrap();
    let request = |second_head: &str| EvaluationWorkspaceRequest {
        merged_as: Some(merged_as.trim().to_owned()),
        tracked_branches: vec!["main".into(), "master".into()],
        ..fixture.request(EvaluationCommit::Comparison {
            pair: crate::ChangePair {
                first_number: 7,
                first_head_oid: first.clone(),
                second_number: 8,
                second_head_oid: second_head.to_owned(),
                target_branch: "master".into(),
            },
            second_merged_as: None,
        })
    };
    let workspace = fixture.pool().prepare(&request(&second)).unwrap();
    assert_eq!(workspace.commit, second);
    assert_eq!(workspace.base_commit, Some(master));
    assert_eq!(workspace.compared_base_commit, Some(base.clone()));
    assert_eq!(
        read(&workspace.directory, "change.txt").as_deref(),
        Some("change, adapted\n")
    );
    // Without a tracked branch that shows where a change begins, the commit
    // GitHub names does; without that either it stays unknown.
    let untracked = |known_bases| EvaluationWorkspaceRequest {
        merged_as: None,
        tracked_branches: vec![],
        known_bases,
        ..request(&second)
    };
    let named = fixture
        .pool()
        .prepare(&untracked(vec![(7, base.clone())]))
        .unwrap();
    assert_eq!(named.compared_base_commit, Some(base.clone()));
    let unknown = fixture.pool().prepare(&untracked(vec![])).unwrap();
    assert_eq!(unknown.compared_base_commit, None);
    // The agent reads the first change here too.
    let shown = test_support::git(
        &fixture.runner,
        Path::new(&workspace.directory),
        &["show", &format!("{first}:change.txt")],
    )
    .unwrap();
    assert_eq!(shown, b"change\n");
    assert_eq!(
        fixture.pool().prepare(&request(&"e".repeat(40))),
        Err(Failure::CommitMissing)
    );
}

/// With a stored token nobody can use, reading ends before Git asks anyone:
/// no other login fetches the second pull request.
#[test]
fn a_comparison_fetches_the_second_pull_request_as_whoever_acts() {
    let fixture = Fixture::new();
    fixture.commit("app.txt", "one\n");
    let first = fixture.pull_request("feature", "change\n");
    let request = |second_head: &str| {
        fixture.request(EvaluationCommit::Comparison {
            pair: crate::ChangePair {
                first_number: 7,
                first_head_oid: first.clone(),
                second_number: 8,
                second_head_oid: second_head.to_owned(),
                target_branch: "main".into(),
            },
            second_merged_as: None,
        })
    };
    // The first change is here already.
    fixture
        .pool()
        .prepare(&fixture.request(at_head(&first)))
        .unwrap();
    test_support::git(
        &fixture.runner,
        &fixture.project,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/acme/widgets.git",
        ],
    )
    .unwrap();
    let github = GitHubAppConnection::with_api(
        termloop_providers::github_app_test_support::FakeGitHubAppApi::new(
            termloop_providers::github_app_test_support::answer_to_ada,
        ),
    );
    github.mark_stored_tokens_unreadable();
    let pool = || fixture.pool().with_github(Some(github.clone()));
    assert_eq!(
        pool().prepare(&request(&"e".repeat(40))),
        Err(Failure::AccessRefused)
    );
    // Held here, nothing has to be fetched but the branches, which are only
    // where the change begins.
    let held = pool().prepare(&request(&first)).unwrap();
    assert_eq!((held.commit, held.base_commit), (first.clone(), None));
}

#[test]
fn the_files_of_a_setup_are_read_at_the_remote_branch_without_a_checkout() {
    let fixture = Fixture::new();
    fixture.commit("package.json", "{}");
    std::fs::create_dir_all(fixture.upstream.join("odd name")).unwrap();
    let head = fixture.commit("odd name/go.mod", "go 1.24\n");
    let pool = fixture.pool();
    let (commit, found) = pool
        .read_branch("project-1", &fixture.project, "main")
        .unwrap();
    assert_eq!(commit, head);
    assert_eq!(found.files.keys().collect::<Vec<_>>(), ["package.json"]);
    // The folder's name keeps it out, and that is said.
    assert!(found.truncated);
    assert!(!fixture.project.join("package.json").exists());
    assert!(!fixture.slot(0).exists());
    assert_eq!(
        pool.read_branch("project-1", &fixture.project, "gone")
            .unwrap_err(),
        Failure::CommitMissing
    );
}

/// Docker Desktop goes on missing what is in a folder that was made again
/// under the name of a removed one, and then refuses the run.
#[test]
fn the_git_data_of_each_run_is_in_a_folder_never_used_before() {
    let fixture = Fixture::new();
    let head = fixture.commit("app.txt", "one\n");
    let request = fixture.request(landed(Some(&head)));
    let pool = fixture.pool();
    let mut seen = std::collections::HashSet::new();
    for _ in 0..3 {
        let workspace = pool.prepare(&request).unwrap();
        let git = pool.git_for_a_copy(&request, &workspace).unwrap();
        assert!(git.join("HEAD").is_file());
        let own = git.parent().unwrap().to_path_buf();
        let place = own.parent().unwrap().to_path_buf();
        assert_eq!(place, fixture.slot(0).with_file_name(git_name(0)));
        // The earlier ones are gone, whatever else is there.
        assert_eq!(std::fs::read_dir(&place).unwrap().count(), 1);
        std::fs::write(place.join("a file"), "").unwrap();
        assert!(seen.insert(own));
    }
}
