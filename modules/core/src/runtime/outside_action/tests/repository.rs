//! An agent action that works with the repository: real temporary Git
//! repositories, and a GitHub that only writes down what it is asked.

use std::sync::Mutex;

use termloop_domain::{PlaybookDeterministicCheck, PlaybookDeterministicCheckKind, TaskLanding};
use termloop_gitio::{CommitIdentity, FetchSource, GitRunner, PushTarget, test_support};
use termloop_providers::{
    AgentGitHubAction, AgentGitHubAnswer, AgentGitHubRequest, GitHubAppContentsAccess,
    GitHubAppFailure, GitHubRepository, LivePullRequest, NewPullRequest, OpenedPullRequest,
};

use super::*;
use crate::companion_integrations::playbook_runtime::tests::pull_request_seven;
use crate::runtime::agent_work::submission::WorkHost;
use crate::runtime::agent_work::submission::tests::FakeWorkHost;
use crate::runtime::playbook_evaluation::workspace::{
    EvaluationWorkspace, EvaluationWorkspaceFailure, EvaluationWorkspaceProvider,
    EvaluationWorkspaceRequest,
};
use crate::runtime::playbook_fixer::submission::ChangeHost;
use crate::runtime::playbook_fixer::submission::tests::FakeHost;
use crate::task_source::PullRequestLandingObservation;

const PICK: &str = "Open a pull request with this change to release.";

struct Hub {
    work: Arc<FakeWorkHost>,
    remote: PathBuf,
    /// Every request that was not only a question about reviews.
    asked: Mutex<Vec<String>>,
    reviews: Mutex<Value>,
    fails: Mutex<Option<GitHubAppFailure>>,
}

impl ChangeHost for Hub {
    fn contents_access(
        &self,
        repository: &GitHubRepository,
    ) -> Result<GitHubAppContentsAccess, GitHubAppFailure> {
        self.work.contents_access(repository)
    }

    fn pull_request(
        &self,
        repository: &GitHubRepository,
        number: u64,
    ) -> Result<LivePullRequest, GitHubAppFailure> {
        self.work.pushes.pull_request(repository, number)
    }

    fn author(&self, repository: &GitHubRepository) -> Result<CommitIdentity, GitHubAppFailure> {
        self.work.author(repository)
    }

    fn push_target(
        &self,
        repository: &GitHubRepository,
        branch: &str,
    ) -> Result<PushTarget, GitHubAppFailure> {
        self.work.push_target(repository, branch)
    }

    fn bypasses_protection(
        &self,
        repository: &GitHubRepository,
        branch: &str,
        exists: bool,
    ) -> Result<bool, GitHubAppFailure> {
        self.work.bypasses_protection(repository, branch, exists)
    }
}

impl WorkHost for Hub {
    fn may_open_pull_requests(
        &self,
        repository: &GitHubRepository,
    ) -> Result<bool, GitHubAppFailure> {
        self.work.may_open_pull_requests(repository)
    }

    fn default_branch(&self, repository: &GitHubRepository) -> Result<String, GitHubAppFailure> {
        self.work.default_branch(repository)
    }

    fn branch_commit(
        &self,
        repository: &GitHubRepository,
        branch: &str,
    ) -> Result<Option<String>, GitHubAppFailure> {
        self.work.branch_commit(repository, branch)
    }

    fn open_pull_request(
        &self,
        repository: &GitHubRepository,
        wanted: &NewPullRequest,
    ) -> Result<OpenedPullRequest, GitHubAppFailure> {
        self.work.open_pull_request(repository, wanted)
    }

    fn find_pull_request(
        &self,
        repository: &GitHubRepository,
        wanted: &NewPullRequest,
    ) -> Result<Option<OpenedPullRequest>, GitHubAppFailure> {
        self.work.find_pull_request(repository, wanted)
    }
}

impl RepositoryHost for Hub {
    fn fetch_source(&self, _: &GitHubRepository) -> Result<FetchSource, GitHubAppFailure> {
        Ok(FetchSource::local_for_tests(&self.remote))
    }

    fn request(
        &self,
        _: &GitHubRepository,
        request: &AgentGitHubRequest,
    ) -> Result<AgentGitHubAnswer, GitHubAppFailure> {
        let answer = |status, body: Value| AgentGitHubAnswer {
            status,
            body: body.to_string(),
            truncated: false,
        };
        let asked = format!("{request:?}");
        if asked.contains("reviews?per_page") {
            return Ok(answer(200, self.reviews.lock().unwrap().clone()));
        }
        let asked_for_an_issue = request.action() == AgentGitHubAction::OpenIssue;
        self.asked.lock().unwrap().push(asked);
        match self.fails.lock().unwrap().take() {
            Some(failure) => Err(failure),
            // GitHub numbers issues and pull requests together.
            None if asked_for_an_issue => Ok(answer(201, json!({"id": 1, "number": 21}))),
            None => Ok(answer(200, json!({"id": 1}))),
        }
    }
}

/// The one place of the pool, a real linked worktree.
struct Place {
    directory: PathBuf,
    released: Mutex<u32>,
}

impl EvaluationWorkspaceProvider for Place {
    fn prepare(
        &self,
        request: &EvaluationWorkspaceRequest,
    ) -> Result<EvaluationWorkspace, EvaluationWorkspaceFailure> {
        assert_eq!(request.slot, 0);
        let crate::runtime::playbook_evaluation::workspace::EvaluationCommit::PullRequestHead {
            head: Some(commit),
        } = &request.commit
        else {
            panic!("it stands at the answered commit");
        };
        Ok(EvaluationWorkspace {
            directory: self.directory.to_str().unwrap().into(),
            commit: commit.clone(),
            base_commit: None,
            compared_base_commit: None,
            rules_commit: None,
        })
    }

    fn release(&self, _: &str) {
        *self.released.lock().unwrap() += 1;
    }
}

struct Repository {
    actions: Fixture,
    hub: Arc<Hub>,
    place: Arc<Place>,
    root: PathBuf,
    git: GitRunner,
    /// The head of pull request 7 and what it was squashed to on `main`.
    head: String,
    landed: String,
}

impl Repository {
    fn new(instructions: &str) -> Self {
        let mut actions = Fixture::new();
        actions.change_action(|action| {
            action.instructions = instructions.into();
            action.tools = vec![];
            action.repository = true;
        });
        let root = actions.run.root.canonicalize().unwrap().join("git");
        std::fs::create_dir_all(root.join("work")).unwrap();
        let git = GitRunner::discover().unwrap();
        let run = |folder: &str, args: &[&str]| run_git(&git, &root.join(folder), args);
        let write = |path: &str, content: &str| {
            let path = root.join("work").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        };
        run("work", &["init", "--quiet", "--initial-branch=main"]);
        write("a.txt", "1\n2\n3\n");
        write(".github/workflows/ci.yml", "on: push\n");
        run("work", &["add", "-A"]);
        run("work", &["commit", "--quiet", "-m", "base"]);
        run("work", &["branch", "release"]);
        run("work", &["checkout", "--quiet", "-b", "feature"]);
        write("a.txt", "one\n2\n3\n");
        run("work", &["commit", "--quiet", "-am", "Say one"]);
        let head = run("work", &["rev-parse", "HEAD"]);
        run("work", &["checkout", "--quiet", "main"]);
        write("b.txt", "b\n");
        run("work", &["add", "-A"]);
        run("work", &["commit", "--quiet", "-m", "Something else"]);
        run("work", &["merge", "--squash", "feature"]);
        run("work", &["commit", "--quiet", "-m", "Say one (#7)"]);
        let landed = run("work", &["rev-parse", "HEAD"]);
        run("", &["init", "--quiet", "--bare", "remote.git"]);
        let remote = root.join("remote.git");
        run(
            "work",
            &[
                "push",
                "--quiet",
                remote.to_str().unwrap(),
                "main",
                "release",
                "feature:refs/pull/7/head",
            ],
        );
        run("work", &["worktree", "add", "--detach", "../slot", &head]);

        let work = FakeWorkHost::new(FakeHost::new(&remote, &head), &remote);
        *work.default_branch.lock().unwrap() = "release".into();
        *work.number.lock().unwrap() = 12;
        let hub = Arc::new(Hub {
            work,
            remote,
            asked: Mutex::default(),
            reviews: Mutex::new(json!([])),
            fails: Mutex::default(),
        });
        let place = Arc::new(Place {
            directory: root.join("slot"),
            released: Mutex::default(),
        });
        let runtime = actions.runtime();
        runtime.outside_actions.host = Some(hub.clone());
        runtime.configure_evaluation_workspaces(place.clone());
        let mut repository = Self {
            actions,
            hub,
            place,
            root,
            git,
            head,
            landed,
        };
        repository.observe(false);
        repository
    }

    /// GitHub says where pull request 7 stands.
    fn observe(&mut self, landed: bool) {
        let on_main = TaskLanding {
            task_id: "pr-task".into(),
            branch: "main".into(),
            commit_oid: self.landed.clone(),
            pull_request_number: Some(7),
            landed_at_epoch_ms: 60_000,
            before_followed: false,
        };
        self.observe_landings(if landed { vec![on_main] } else { vec![] });
    }

    fn observe_landings(&mut self, landings: Vec<TaskLanding>) {
        let landed = !landings.is_empty();
        let root = self.actions.run.root.clone();
        let (head, now) = (self.head.clone(), if landed { 60_000 } else { 30_000 });
        let mut observation = pull_request_seven(&root, Some(&head), now);
        if landed {
            observation.candidates.clear();
            observation.landings = Some(PullRequestLandingObservation {
                landings,
                ..Default::default()
            });
        }
        let runtime = self.actions.runtime();
        let generation = runtime
            .task_source_view_by_id("pr-source")
            .unwrap()
            .configuration
            .generation;
        let plan = runtime
            .prepare_task_source_refresh("pr-source", generation, now)
            .unwrap();
        runtime
            .apply_task_source_refresh(
                plan,
                crate::TaskSourceRefreshOutcome::Observed(Box::new(observation)),
                now,
            )
            .unwrap();
    }

    fn at(&self, folder: &str, args: &[&str]) -> String {
        run_git(&self.git, &self.root.join(folder), args)
    }

    /// The one preparation due at `at`, done.
    fn prepare(&mut self, at: u64) -> PreparedRepositoryAction {
        let runtime = self.actions.runtime();
        assert!(runtime.plan_due_outside_actions(at).0.is_empty());
        let mut due = runtime.take_repository_action_preparations();
        assert_eq!(due.len(), 1);
        assert_eq!(self.actions.view()["state"], "waiting");
        // A second pass does not start it twice.
        assert!(self.actions.nothing_starts(at));
        assert!(
            self.actions
                .runtime()
                .take_repository_action_preparations()
                .is_empty()
        );
        due.remove(0).prepare()
    }

    /// Its agent runs and holds `TOKEN`.
    fn start(&mut self, at: u64) -> (String, Box<AgentLaunchPlan>) {
        let prepared = self.prepare(at);
        let runtime = self.actions.runtime();
        let (run_id, plan) = runtime
            .settle_repository_action(prepared, at)
            .expect("it starts");
        let session_id = plan.session_identity().0;
        self.actions.run.register_as(
            &session_id,
            AgentMcpRole::OutsideAction {
                run_id: run_id.clone(),
            },
            TOKEN,
        );
        self.actions
            .runtime()
            .outside_actions
            .note_started(&run_id, &session_id);
        (run_id, plan)
    }

    fn answered(instructions: &str) -> (Self, String) {
        let mut repository = Self::new(instructions);
        repository.actions.answer(PlaybookStepVerdict::Passed, NOW);
        let (run_id, _) = repository.start(NOW);
        (repository, run_id)
    }

    fn call(&mut self, name: &str, arguments: Value) -> Result<Value, String> {
        let runtime = self.actions.runtime();
        let outcome = runtime
            .plan_repository_tool(TOKEN, name, arguments, NOW + 1)
            .unwrap()
            .execute();
        runtime.settle_repository_tool(&outcome);
        // Whatever it says, it names no folder of the server.
        let said = format!("{:?}", outcome.answer);
        assert!(!said.contains(self.root.to_str().unwrap()), "{said}");
        outcome.answer
    }

    fn git(&mut self, arguments: &[&str]) -> Value {
        self.call("git", json!({"arguments": arguments})).unwrap()
    }

    fn github(&mut self, method: &str, path: &str, body: Value) -> Result<Value, String> {
        let mut arguments = json!({"method": method, "path": path});
        if !body.is_null() {
            arguments["body"] = body;
        }
        self.call("github", arguments)
    }

    fn approve(&mut self) -> Result<Value, String> {
        self.github("POST", "/pulls/7/reviews", json!({"event": "APPROVE"}))
    }

    fn work(&mut self) -> &mut RepositoryWork {
        let run = self
            .actions
            .run
            .runtime
            .outside_actions
            .runs
            .values_mut()
            .next()
            .unwrap();
        Arc::get_mut(run.repository.as_mut().unwrap()).unwrap()
    }
}

fn run_git(git: &GitRunner, folder: &Path, args: &[&str]) -> String {
    let output =
        test_support::git(git, folder, args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
    String::from_utf8(output).unwrap().trim().to_owned()
}

#[test]
fn after_a_direct_merge_it_gets_the_commits_the_pull_request_made() {
    let mut repository = Repository::new(PICK);
    let first = TaskLanding {
        task_id: "pr-task".into(),
        branch: "development".into(),
        commit_oid: repository.landed.clone(),
        pull_request_number: Some(7),
        landed_at_epoch_ms: 50_000,
        before_followed: false,
    };
    // The branch was found at a commit that is not the change.
    let direct = TaskLanding {
        branch: "main".into(),
        commit_oid: "f".repeat(40),
        pull_request_number: None,
        landed_at_epoch_ms: 60_000,
        ..first.clone()
    };
    repository.observe_landings(vec![first]);
    // The answered step waits for that branch.
    let runtime = repository.actions.runtime();
    let mut playbook = runtime.store.playbook_configurations()[0].clone();
    playbook.revision += 1;
    playbook.milestones[0].deterministic_check = Some(PlaybookDeterministicCheck {
        kind: PlaybookDeterministicCheckKind::ChangeReachedBranch,
        base_branch: Some("main".into()),
    });
    let revision = runtime.state_revision();
    runtime
        .store
        .set_playbook_configuration(&runtime.write_authority, playbook, revision)
        .unwrap();
    runtime
        .store
        .apply_pull_request_landing_update(
            &runtime.write_authority,
            termloop_store::PullRequestLandingUpdate {
                landings: vec![direct],
                ..Default::default()
            },
        )
        .unwrap();
    repository.actions.answer(PlaybookStepVerdict::Passed, NOW);
    let (_, plan) = repository.start(NOW);
    let context = plan.outside_action_context.as_ref().unwrap();
    let change = context.repository.clone().unwrap().landed.unwrap();
    assert_eq!((change.branch.as_str(), change.how), ("main", "squash"));
    assert_eq!(change.commits, [repository.landed.as_str()]);
}

#[test]
fn it_picks_a_landed_change_to_another_branch_and_opens_its_pull_request() {
    let mut repository = Repository::new(PICK);
    repository.observe(true);
    repository.actions.answer(PlaybookStepVerdict::Passed, NOW);
    let (run_id, plan) = repository.start(NOW);
    let landed = repository.landed.clone();
    let facts = plan
        .outside_action_context
        .as_ref()
        .unwrap()
        .repository
        .clone()
        .unwrap();
    assert_eq!(facts.followed_branches, ["main", "release"]);
    assert_eq!(facts.step_branch.as_deref(), Some("main"));
    let change = facts.landed.unwrap();
    assert_eq!((change.branch.as_str(), change.how), ("main", "squash"));
    assert_eq!(change.commits, [landed.as_str()]);

    // Nothing is pushed before there is something.
    assert!(
        repository
            .call("push_branch", json!({"name": "x"}))
            .is_err()
    );
    assert_eq!(
        repository.git(&["switch", "-c", "pick", "origin/release"])["exitCode"],
        0
    );
    assert_eq!(repository.git(&["cherry-pick", &landed])["exitCode"], 0);
    let pushed = repository
        .call("push_branch", json!({"name": "Pick #7 to release"}))
        .unwrap();
    let branch = pushed["branch"].as_str().unwrap().to_owned();
    assert!(branch.starts_with("termloop/workflow-action-"), "{branch}");
    assert!(branch.ends_with("-pick-7-to-release"), "{branch}");
    let reference = format!("refs/heads/{branch}");
    assert_eq!(
        repository.at("remote.git", &["rev-parse", &reference]),
        pushed["commit"]
    );
    // The same name is never pushed again, and the followed ones stand.
    assert!(
        repository
            .call("push_branch", json!({"name": "Pick #7 to release"}))
            .is_err()
    );
    assert_eq!(repository.at("remote.git", &["rev-parse", "main"]), landed);

    let open = |head: &str, base: &str| json!({"title": "Say one", "body": "From #7", "head": head, "base": base});
    for (head, base) in [("feature", "release"), (branch.as_str(), "elsewhere")] {
        assert!(
            repository
                .github("POST", "/pulls", open(head, base))
                .is_err()
        );
    }
    let opened = repository
        .github("POST", "/pulls", open(&branch, "release"))
        .unwrap();
    assert_eq!(opened["number"], 12);
    assert_eq!(repository.hub.work.opened.lock().unwrap().len(), 1);
    repository
        .actions
        .report(
            json!({"outcome": "done", "message": "Opened #12."}),
            NOW + 2,
        )
        .unwrap();
    assert_eq!(
        repository.actions.view()["pullRequests"],
        json!([{"number": 12, "url": "https://github.com/acme/widgets/pull/12"}])
    );
    // It is this server's own, and carries the same change.
    let project = repository.actions.run.project.clone();
    let runtime = repository.actions.runtime();
    let own = runtime.own_pull_requests(&project);
    assert_eq!((own.len(), own[0].number), (1, 12));
    assert_eq!(own[0].commits, [pushed["commit"].as_str().unwrap()]);
    let run = runtime
        .store
        .playbook_action_runs()
        .iter()
        .find(|run| run.id == run_id)
        .unwrap();
    assert!(run.opened[0].is("acme/widgets", 12));
}

#[test]
fn a_conflict_can_be_resolved_or_given_up_and_leaves_nothing_behind() {
    let (mut repository, _) = Repository::answered(PICK);
    let landed = repository.landed.clone();
    repository.git(&["switch", "-c", "other", "origin/release"]);
    repository
        .call(
            "file_edit",
            json!({"path": "a.txt", "oldText": "1\n", "newText": "uno\n"}),
        )
        .unwrap();
    repository.git(&["commit", "-a", "-m", "Say uno"]);
    assert_ne!(repository.git(&["cherry-pick", &landed])["exitCode"], 0);
    let refused = repository
        .call("push_branch", json!({"name": "x"}))
        .unwrap_err();
    assert!(refused.contains("not finished"), "{refused}");
    repository.git(&["cherry-pick", "--abort"]);
    assert_ne!(repository.git(&["cherry-pick", &landed])["exitCode"], 0);
    let read = repository
        .call("file_read", json!({"path": "a.txt"}))
        .unwrap();
    assert!(read["content"].as_str().unwrap().contains("<<<<<<<"));
    repository
        .call(
            "file_write",
            json!({"path": "a.txt", "content": "one\n2\n3\n"}),
        )
        .unwrap();
    repository.git(&["add", "a.txt"]);
    assert_eq!(
        repository.git(&["cherry-pick", "--continue"])["exitCode"],
        0
    );
    // The Project's own refs and settings are as they were.
    assert_eq!(
        repository.at("work", &["for-each-ref", "--format=%(refname)"]),
        "refs/heads/feature\nrefs/heads/main\nrefs/heads/release"
    );
}

#[test]
fn a_protected_file_is_only_carried_as_it_is() {
    let (mut repository, _) = Repository::answered(PICK);
    repository.git(&["switch", "-c", "ci", "origin/release"]);
    repository
        .call(
            "file_write",
            json!({"path": ".github/workflows/ci.yml", "content": "on: [push]\n"}),
        )
        .unwrap();
    repository.git(&["commit", "-a", "-m", "Other rules"]);
    let refused = repository
        .call("push_branch", json!({"name": "ci"}))
        .unwrap_err();
    assert!(refused.contains(".github/workflows/ci.yml"), "{refused}");
}

#[test]
fn it_approves_once_and_only_the_answered_commit() {
    let (mut repository, _) = Repository::answered("Approve it.");
    let head = repository.head.clone();
    // Another pull request, no decision, or a commit of its own choice.
    for (path, body) in [
        ("/pulls/8/reviews", json!({"event": "APPROVE"})),
        ("/pulls/7/reviews", json!({"body": "Fine"})),
        (
            "/pulls/7/reviews",
            json!({"event": "APPROVE", "commit_id": HEAD_B}),
        ),
    ] {
        assert!(repository.github("POST", path, body).is_err());
    }
    assert!(repository.hub.asked.lock().unwrap().is_empty());
    assert_eq!(repository.approve().unwrap()["status"], 200);
    let asked = repository.hub.asked.lock().unwrap().pop().unwrap();
    assert!(
        asked.contains("APPROVE") && asked.contains(&head),
        "{asked}"
    );

    // Somebody else's approval, or one of another commit, is not its own.
    let review = |user: &str, commit: &str, state: &str| json!({"user": user, "commit_id": commit, "state": state});
    let own = "termloop-teams-acme[bot]";
    *repository.hub.reviews.lock().unwrap() = json!([
        review(own, &head, "APPROVED"),
        review(own, &head, "COMMENTED"),
        review("dana", &head, "CHANGES_REQUESTED"),
    ]);
    assert_eq!(repository.approve().unwrap()["status"], "alreadyDone");
    assert!(repository.hub.asked.lock().unwrap().is_empty());
    *repository.hub.reviews.lock().unwrap() = json!([
        review(own, &head, "APPROVED"),
        review(own, &head, "DISMISSED"),
        review("dana", &head, "APPROVED"),
    ]);
    // No answer is not a no.
    *repository.hub.fails.lock().unwrap() = Some(GitHubAppFailure::Timeout);
    assert!(
        repository
            .approve()
            .unwrap_err()
            .contains("may have happened")
    );
    repository.hub.asked.lock().unwrap().clear();

    repository.hub.work.pushes.live.lock().unwrap().head_commit = HEAD_B.into();
    assert!(repository.approve().unwrap_err().contains("newer commit"));
    repository.hub.work.pushes.live.lock().unwrap().head_commit = head;
    repository.work().wrote_change = true;
    assert!(repository.approve().unwrap_err().contains("wrote"));
    assert!(repository.hub.asked.lock().unwrap().is_empty());
}

#[test]
fn what_everyone_would_see_holds_no_credential() {
    let (mut repository, _) = Repository::answered("Comment.");
    let token = format!("ghp_{}", "a".repeat(36));
    assert!(
        repository
            .github("POST", "/issues/7/comments", json!({"body": token}))
            .is_err()
    );
    // Another pull request keeps the branch it goes to.
    assert!(
        repository
            .github("PATCH", "/pulls/8", json!({"base": "release"}))
            .is_err()
    );
    assert!(repository.hub.asked.lock().unwrap().is_empty());
    repository
        .github("POST", "/issues/7/comments", json!({"body": "Arrived."}))
        .unwrap();
}

#[test]
fn it_changes_only_the_answered_pull_request_and_what_it_created() {
    let (mut repository, _) = Repository::answered("Close it.");
    let close = json!({"state": "closed"});
    let changes = |number: u64| {
        [
            ("PATCH", format!("/pulls/{number}"), close.clone()),
            // The same pull request by its other path.
            ("PATCH", format!("/issues/{number}"), close.clone()),
            (
                "POST",
                format!("/issues/{number}/labels"),
                json!({"labels": ["x"]}),
            ),
            (
                "POST",
                format!("/issues/{number}/assignees"),
                json!({"assignees": ["dana"]}),
            ),
            (
                "POST",
                format!("/pulls/{number}/requested_reviewers"),
                json!({"reviewers": ["dana"]}),
            ),
        ]
    };
    for (method, path, body) in changes(8).into_iter().chain(changes(21)) {
        let refused = repository.github(method, &path, body).unwrap_err();
        assert!(refused.contains("Only pull request 7"), "{path}: {refused}");
    }
    assert!(repository.hub.asked.lock().unwrap().is_empty());
    for (method, path, body) in changes(7) {
        repository.github(method, &path, body).unwrap();
    }
    // A comment may go anywhere.
    repository
        .github("POST", "/issues/8/comments", json!({"body": "See #7."}))
        .unwrap();
    // One GitHub did not clearly create stays somebody else's.
    *repository.hub.fails.lock().unwrap() = Some(GitHubAppFailure::Timeout);
    let issue = json!({"title": "Follow up"});
    assert!(repository.github("POST", "/issues", issue.clone()).is_err());
    assert!(
        repository
            .github("PATCH", "/issues/21", close.clone())
            .is_err()
    );
    repository.github("POST", "/issues", issue).unwrap();
    repository
        .github("PATCH", "/issues/21", close.clone())
        .unwrap();
    // A pull request it opened.
    repository.work().done.lock().unwrap().opened.push(12);
    repository
        .github("PATCH", "/pulls/12", close.clone())
        .unwrap();
    assert!(repository.github("PATCH", "/pulls/8", close).is_err());
}

#[test]
fn it_writes_to_the_developer_on_the_pull_request() {
    let mut repository = Repository::new("Say that it arrived.");
    repository.actions.change_action(|action| {
        action.recipient = Some(termloop_domain::PlaybookActionRecipient::Developer);
    });
    repository.observe(false);
    repository.actions.answer(PlaybookStepVerdict::Passed, NOW);
    let (_, plan) = repository.start(NOW);
    let recipient = plan
        .outside_action_context
        .as_ref()
        .unwrap()
        .recipient
        .clone()
        .unwrap();
    assert_eq!(recipient.services, ["GitHub"]);
    let login = recipient.login;
    let message = json!({"service": "GitHub", "name": "x", "text": "Told them."}).to_string();
    repository
        .actions
        .report(json!({"outcome": "done", "message": message}), NOW + 1)
        .unwrap();
    assert_eq!(
        repository.actions.view()["sentTo"],
        json!({"login": login, "name": login, "service": "GitHub"})
    );
}

#[test]
fn it_has_ten_minutes_and_its_checkout_only_while_it_runs() {
    let (mut repository, _) = Repository::answered(PICK);
    let end = NOW + REPOSITORY_RUN_BOUND_MS;
    let read = json!({"path": "a.txt"});
    let call = repository
        .actions
        .runtime()
        .plan_repository_tool(TOKEN, "file_read", read.clone(), end - 1)
        .unwrap();
    assert!(
        repository
            .actions
            .runtime()
            .plan_repository_tool(TOKEN, "file_read", read.clone(), end)
            .is_err()
    );
    let runtime = repository.actions.runtime();
    assert!(!runtime.end_finished_outside_actions(end - 1));
    assert!(runtime.end_finished_outside_actions(end));
    assert_eq!(repository.actions.view()["reason"], "timedOut");
    let session = repository.actions.run.runtime.outside_actions.ended[0]
        .session_id
        .clone();
    repository.actions.agent_ends(&session);
    // The call that was on its way still holds the checkout, and does nothing.
    let released = |repository: &mut Repository| {
        repository.actions.nothing_starts(end + 1);
        repository
            .actions
            .runtime()
            .release_ended_evaluation_workspaces();
        *repository.place.released.lock().unwrap()
    };
    assert_eq!(released(&mut repository), 0);
    assert!(call.execute().answer.unwrap_err().contains("over"));
    assert_eq!(released(&mut repository), 1);
    let kept = std::fs::read_dir(repository.actions.run.root.join("fixer-commits"))
        .map_or(0, Iterator::count);
    assert_eq!(kept, 0);
}

#[test]
fn it_waits_for_github_and_gives_up_what_never_works() {
    let mut repository = Repository::new(PICK);
    repository.actions.answer(PlaybookStepVerdict::Passed, NOW);
    *repository.hub.work.pushes.access.lock().unwrap() = GitHubAppContentsAccess::NoApp;
    let prepared = repository.prepare(NOW);
    let runtime = repository.actions.runtime();
    assert!(runtime.settle_repository_action(prepared, NOW).is_none());
    assert_eq!(repository.actions.view()["state"], "waiting");
    assert_eq!(repository.actions.view()["reason"], "githubNotConnected");
    assert_eq!(*repository.place.released.lock().unwrap(), 1);

    *repository.hub.work.pushes.access.lock().unwrap() = GitHubAppContentsAccess::Write;
    std::fs::remove_dir_all(repository.root.join("remote.git")).unwrap();
    let mut at = NOW;
    for start in 1..=STARTS_MAX {
        at += 2 * HOUR;
        let prepared = repository.prepare(at);
        let runtime = repository.actions.runtime();
        assert!(runtime.settle_repository_action(prepared, at).is_none());
        let state = repository.actions.view()["state"].clone();
        assert_eq!(state == "failed", start == STARTS_MAX, "{state}");
    }
    assert_eq!(repository.actions.view()["reason"], "repositoryUnavailable");

    // Without any connection it says so at once.
    let mut fixture = Fixture::new();
    fixture.change_action(|action| action.repository = true);
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    assert!(fixture.nothing_starts(NOW));
    assert_eq!(fixture.view()["reason"], "githubNotConnected");
}

#[test]
fn an_agent_without_the_repository_reaches_none_of_it() {
    let mut fixture = Fixture::new();
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    let (run_id, _) = fixture.start(NOW);
    assert!(!fixture.runtime().outside_action_has_repository(&run_id));
    for (name, arguments) in [
        ("file_read", json!({"path": "a.txt"})),
        ("git", json!({"arguments": ["log"]})),
        ("github", json!({"method": "GET", "path": "/pulls"})),
    ] {
        assert!(matches!(
            fixture
                .runtime()
                .plan_repository_tool(TOKEN, name, arguments, NOW + 1),
            Err(CoreError::CapabilityDenied)
        ));
    }
}

#[test]
fn it_never_starts_for_a_pull_request_of_its_own() {
    // The change moves on and is answered no again. That starts it once
    // more, but not when its pull request is one an action opened itself.
    for own in [false, true] {
        let mut repository = Repository::new(PICK);
        repository.actions.change_step(|step| {
            step.on_no = PlaybookNoExit::Stay;
            step.on_no_actions = std::mem::take(&mut step.on_yes_actions);
        });
        repository.actions.answer(PlaybookStepVerdict::Blocked, NOW);
        let (run_id, _) = repository.start(NOW);
        repository
            .actions
            .report(json!({"outcome": "done", "message": "Done."}), NOW + 1)
            .unwrap();
        let root = repository.actions.run.root.clone();
        let runtime = repository.actions.runtime();
        assert!(!runtime.is_pull_request_of_an_agent_action("pr-task"));
        if own {
            let opened = termloop_domain::PlaybookAgentPullRequest {
                repository: "acme/widgets".into(),
                number: 7,
                branch: "termloop/workflow-action-1-pick".into(),
                base_branch: "release".into(),
                commits: vec![HEAD_A.into()],
            };
            runtime
                .store
                .note_agent_pull_request(&runtime.write_authority, &run_id, opened)
                .unwrap();
            assert!(runtime.is_pull_request_of_an_agent_action("pr-task"));
        }
        refresh_pull_request_seven(runtime, &root, Some(HEAD_B), NOW + 2, NOW + 2);
        repository
            .actions
            .answer(PlaybookStepVerdict::Blocked, NOW + 100 * HOUR);
        let runs = repository.actions.runtime().store.playbook_action_runs();
        assert_eq!(runs.len(), if own { 1 } else { 2 });
    }
}

#[test]
fn a_step_takes_it_without_outside_tools() {
    let mut fixture = Fixture::new();
    let act = json!({
        "kind": "agent", "name": "Pick", "instructions": PICK, "tools": [], "repository": true,
    });
    fixture
        .save(|step| step["onNoActions"] = json!([act.clone()]))
        .unwrap();
    let project = fixture.run.project.clone();
    let saved = fixture.runtime().playbook_value(&project).unwrap();
    // An empty list is left out.
    let mut act = act;
    act.as_object_mut().unwrap().remove("tools");
    assert_eq!(saved["milestones"][0]["onNoActions"][0], act);
}
