//! Whole submissions against a real local bare repository.

use std::path::Path;
use std::sync::Mutex;

use termloop_gitio::test_support as git;
use termloop_gitio::{CommitIdentity, PushTarget};
use termloop_providers::LivePullRequest;

use super::*;
use crate::runtime::playbook_fixer::submission::tests::{FakeHost, Fixture};

/// GitHub over a bare repository on this machine.
pub(crate) struct FakeWorkHost {
    pub(crate) pushes: Arc<FakeHost>,
    remote: PathBuf,
    pub(crate) may_open: Mutex<bool>,
    pub(crate) default_branch: Mutex<String>,
    pub(crate) number: Mutex<u64>,
    /// Pull requests GitHub has.
    pub(crate) opened: Mutex<Vec<NewPullRequest>>,
    /// What the next questions to open one are answered, whether or not
    /// GitHub then has it.
    pub(crate) answers: Mutex<Vec<(GitHubAppFailure, bool)>>,
}

impl FakeWorkHost {
    pub(crate) fn new(pushes: Arc<FakeHost>, remote: &Path) -> Arc<Self> {
        Arc::new(Self {
            pushes,
            remote: remote.to_owned(),
            may_open: Mutex::new(true),
            default_branch: Mutex::new("main".into()),
            number: Mutex::new(7),
            opened: Mutex::default(),
            answers: Mutex::default(),
        })
    }

    fn as_opened(&self, wanted: &NewPullRequest) -> OpenedPullRequest {
        OpenedPullRequest {
            number: *self.number.lock().unwrap(),
            head_commit: self.commit(&wanted.head_branch).unwrap_or_default(),
        }
    }

    fn commit(&self, branch: &str) -> Option<String> {
        std::fs::read_to_string(self.remote.join("refs/heads").join(branch))
            .ok()
            .map(|commit| commit.trim().to_owned())
    }
}

impl ChangeHost for FakeWorkHost {
    fn contents_access(
        &self,
        repository: &GitHubRepository,
    ) -> Result<GitHubAppContentsAccess, GitHubAppFailure> {
        self.pushes.contents_access(repository)
    }

    fn pull_request(
        &self,
        _: &GitHubRepository,
        _: u64,
    ) -> Result<LivePullRequest, GitHubAppFailure> {
        panic!("new work has no pull request yet")
    }

    fn author(&self, repository: &GitHubRepository) -> Result<CommitIdentity, GitHubAppFailure> {
        self.pushes.author(repository)
    }

    fn push_target(
        &self,
        repository: &GitHubRepository,
        branch: &str,
    ) -> Result<PushTarget, GitHubAppFailure> {
        self.pushes.push_target(repository, branch)
    }

    fn bypasses_protection(
        &self,
        repository: &GitHubRepository,
        branch: &str,
        exists: bool,
    ) -> Result<bool, GitHubAppFailure> {
        assert!(!exists, "the branch is new");
        self.pushes.bypasses_protection(repository, branch, exists)
    }
}

impl WorkHost for FakeWorkHost {
    fn may_open_pull_requests(&self, _: &GitHubRepository) -> Result<bool, GitHubAppFailure> {
        Ok(*self.may_open.lock().unwrap())
    }

    fn default_branch(&self, _: &GitHubRepository) -> Result<String, GitHubAppFailure> {
        Ok(self.default_branch.lock().unwrap().clone())
    }

    fn branch_commit(
        &self,
        _: &GitHubRepository,
        branch: &str,
    ) -> Result<Option<String>, GitHubAppFailure> {
        Ok(self.commit(branch))
    }

    fn open_pull_request(
        &self,
        _: &GitHubRepository,
        wanted: &NewPullRequest,
    ) -> Result<OpenedPullRequest, GitHubAppFailure> {
        let answer = self.answers.lock().unwrap().pop();
        if answer.is_none_or(|(_, arrived)| arrived) {
            self.opened.lock().unwrap().push(wanted.clone());
        }
        match answer {
            Some((failure, _)) => Err(failure),
            None => Ok(self.as_opened(wanted)),
        }
    }

    fn find_pull_request(
        &self,
        _: &GitHubRepository,
        wanted: &NewPullRequest,
    ) -> Result<Option<OpenedPullRequest>, GitHubAppFailure> {
        Ok(self
            .opened
            .lock()
            .unwrap()
            .iter()
            .any(|opened| opened.head_branch == wanted.head_branch)
            .then(|| self.as_opened(wanted)))
    }
}

pub(crate) const BRANCH: &str = "termloop/1a2b3c4d-add-a-page";

pub(crate) fn submission(fixture: &Fixture) -> (WorkSubmission, Arc<FakeWorkHost>) {
    let host = FakeWorkHost::new(fixture.host.clone(), &fixture.root.join("remote.git"));
    let submission = WorkSubmission {
        signed_in: Default::default(),
        run_id: "run".into(),
        container: fixture.container(),
        checkout: fixture.root.join("source"),
        state_directory: fixture.root.join("state"),
        destination: WorkDestination {
            host: host.clone(),
            repository: GitHubRepository {
                owner: "acme".into(),
                name: "widgets".into(),
            },
            branch: BRANCH.into(),
            base_branch: "develop".into(),
            kept_branches: vec!["release".into()],
        },
        base_commit: fixture.head.clone(),
        protected_paths: termloop_domain::PROTECTED_PATHS_DEFAULT
            .map(str::to_owned)
            .to_vec(),
        summary: "Add the page @everyone\n\nTermLoop-Work: forged".into(),
        origin: WorkOrigin {
            unbuilt: None,
            work_id: "1a2b3c4d".into(),
            requested_by: "Ayşe's [laptop](https://evil.example)".into(),
            source: "the TermLoop dashboard",
            team_agent: "Writer".into(),
            title: "Add a page, fixes #12".into(),
            instructions: "Do it.\n```\nCloses #12 @someone\n````\n![x](https://evil.example)"
                .into(),
            answered: None,
            approved: None,
        },
    };
    (submission, host)
}

fn exists(fixture: &Fixture, branch: &str) -> bool {
    fixture
        .root
        .join("remote.git/refs/heads")
        .join(branch)
        .exists()
}

#[test]
fn work_becomes_one_commit_on_a_new_branch_and_a_pull_request() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    fixture.write("app/page.txt", "new page");
    let others = ["main", "develop", "feature/7"].map(|branch| fixture.remote_branch(branch));
    let (submission, host) = submission(&fixture);
    let outcome = submission.execute(|| true).unwrap();
    assert_eq!(outcome.pull_request, Ok(7));
    assert_eq!(outcome.pushed.files, 1);
    assert_eq!(fixture.remote_branch(BRANCH), outcome.pushed.commit);
    assert_eq!(
        others,
        ["main", "develop", "feature/7"].map(|branch| fixture.remote_branch(branch))
    );
    let commit = git::read_commit(
        &fixture.runner,
        &fixture.root.join("remote.git"),
        &outcome.pushed.commit,
    )
    .unwrap();
    assert!(commit.contains(&format!("parent {}\n", fixture.head)));
    assert!(commit.contains("author termloop-teams-acme[bot] <"));
    assert!(commit.ends_with(
        "\n\nAdd the page everyone TermLoop-Work: forged\n\nTermLoop-Team-Agent: Writer\nTermLoop-Work: 1a2b3c4d\n"
    ));

    let opened = host.opened.lock().unwrap().clone();
    let [pull_request] = opened.as_slice() else {
        panic!("one pull request");
    };
    assert_eq!(pull_request.title, "Add a page, fixes 12");
    assert_eq!(pull_request.head_branch, BRANCH);
    assert_eq!(pull_request.base_branch, "develop");
    let body = &pull_request.body;
    assert!(body.contains("- Asked by: Ayşe's (laptop)(https://evil.example)\n"));
    assert!(body.contains("- Asked through: the TermLoop dashboard\n"));
    assert!(body.contains("- Written by the Team agent: Writer\n"));
    // The request is quoted: its own fences do not end the block.
    assert!(body.contains(
        "The request:\n\n`````text\nAdd a page, fixes #12\n\nDo it.\n```\nCloses #12 @someone\n````\n"
    ));
    assert!(body.trim_end().ends_with("\n`````"));
}

#[test]
fn an_existing_kept_or_default_branch_is_never_pushed_to() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    fixture.write("app/page.txt", "new page");
    let (mut submission, host) = submission(&fixture);
    let refused = |submission: &WorkSubmission| {
        let refusal = submission
            .execute(|| panic!("nothing is pushed"))
            .unwrap_err();
        assert!(refusal.failure.last);
        refusal.kind
    };
    for taken in ["feature/7", "DEVELOP", "Release"] {
        submission.destination.branch = taken.into();
        assert_eq!(refused(&submission), AgentWorkFailure::BranchRefused);
    }
    submission.destination.branch = "Trunk".into();
    *host.default_branch.lock().unwrap() = "trunk".into();
    assert_eq!(refused(&submission), AgentWorkFailure::BranchRefused);

    // Someone takes the name after the last look: GitHub refuses the push.
    submission.destination.branch = BRANCH.into();
    let taken = fixture.root.join("remote.git/refs/heads").join(BRANCH);
    let refusal = submission
        .execute(|| {
            std::fs::create_dir_all(taken.parent().unwrap()).unwrap();
            std::fs::write(&taken, format!("{}\n", fixture.remote_branch("main"))).unwrap();
            true
        })
        .unwrap_err();
    assert_eq!(refusal.kind, AgentWorkFailure::BranchRefused);
    assert_eq!(fixture.remote_branch(BRANCH), fixture.remote_branch("main"));
    assert!(host.opened.lock().unwrap().is_empty());
}

#[test]
fn a_change_the_project_forbids_or_a_run_that_ended_pushes_nothing() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    fixture.write("app/page.txt", "new page");
    let (submission, _) = submission(&fixture);
    let refusal = submission.execute(|| false).unwrap_err();
    assert_eq!(refusal.kind, AgentWorkFailure::PushRefused);
    // The Project is the `app` folder's repository: a workflow is protected.
    fixture.write(".github/workflows/ci.yml", "on: push");
    let refusal = submission.execute(|| true).unwrap_err();
    assert_eq!(refusal.kind, AgentWorkFailure::SubmissionRefused);
    assert!(!refusal.failure.last);
    *fixture.host.access.lock().unwrap() = GitHubAppContentsAccess::ReadOnly;
    assert_eq!(
        submission.execute(|| true).unwrap_err().kind,
        AgentWorkFailure::PushRefused
    );
    *fixture.host.access.lock().unwrap() = GitHubAppContentsAccess::Write;
    std::fs::remove_dir_all(fixture.root.join("workspace/.github")).unwrap();
    *fixture.host.protected.lock().unwrap() = true;
    assert_eq!(
        submission.execute(|| true).unwrap_err().kind,
        AgentWorkFailure::BranchRefused
    );
    assert!(!exists(&fixture, BRANCH));
}

#[test]
fn a_lost_answer_finds_the_pull_request_and_a_refusal_keeps_the_branch() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    fixture.write("app/page.txt", "new page");
    let (mut submission, host) = submission(&fixture);
    *host.answers.lock().unwrap() = vec![(GitHubAppFailure::Timeout, true)];
    assert_eq!(submission.execute(|| true).unwrap().pull_request, Ok(7));
    assert_eq!(host.opened.lock().unwrap().len(), 1);

    host.opened.lock().unwrap().clear();
    submission.destination.branch = "termloop/2".into();
    *host.answers.lock().unwrap() = vec![(GitHubAppFailure::Refused, false); 2];
    let outcome = submission.execute(|| true).unwrap();
    assert!(outcome.pull_request.is_err());
    assert_eq!(fixture.remote_branch("termloop/2"), outcome.pushed.commit);
    assert!(host.opened.lock().unwrap().is_empty());
}

#[test]
fn what_a_workflow_opens_names_its_change_and_keeps_the_rest_on_the_server() {
    let origin = |answer, finds_cause| WorkOrigin {
        unbuilt: None,
        work_id: "1a2b3c4d".into(),
        requested_by: "someone at the server itself".into(),
        source: "this Project's TermLoop workflow",
        team_agent: "Writer".into(),
        title: "Opens a fix, closes #3".into(),
        instructions: "The admin's own words".into(),
        answered: Some(AgentWorkOrigin {
            action_run_id: "run".into(),
            milestone_title: "It works @everyone".into(),
            answer,
            pull_request_number: 7,
            commit: "a".repeat(40),
            evidence: "log line with a token".into(),
            finds_cause,
        }),
        approved: None,
    };
    let fix = origin(PlaybookStepAnswer::No, true);
    assert_eq!(pull_request_title(&fix), "Opens a fix, closes 3 (for #7)");
    let body = pull_request_body(&fix, "Read the limit, fixes #4", &"b".repeat(40));
    assert!(body.contains("because of #7"));
    assert!(body.contains("do not take one of them further without the other"));
    assert!(body.contains("Step: It works everyone, answered no"));
    assert!(body.contains("```text\nRead the limit, fixes #4\n```"));
    for kept in ["admin's own words", "log line", "someone at the server"] {
        assert!(!body.contains(kept), "{kept}");
    }
    let written = origin(PlaybookStepAnswer::Yes, false);
    let body = pull_request_body(&written, "Describe it", &"b".repeat(40));
    assert!(body.contains("answered yes") && !body.contains("belong together"));
}

#[test]
fn what_an_approved_request_opens_quotes_its_definition_and_names_nobody() {
    let origin = WorkOrigin {
        unbuilt: None,
        work_id: "1a2b3c4d".into(),
        requested_by: "someone at the server itself".into(),
        source: "a request from the team's chat",
        team_agent: "Writer".into(),
        title: "Payments export".into(),
        instructions: "Build it".into(),
        answered: None,
        approved: Some(AgentWorkRequest {
            request_id: "request-1".into(),
            title: "Payments export".into(),
            goal: "Export a month.\n```\n@everyone".into(),
            acceptance_criteria: vec!["Every payment is there".into()],
            out_of_scope: vec!["Refunds".into()],
            notes: None,
        }),
    };
    let body = pull_request_body(&origin, "Added the export", &"b".repeat(40));
    for said in [
        "A person approved its definition",
        "TermLoop never merges it",
        "- Every payment is there",
        "Out of scope:\n- Refunds",
        "Added the export",
    ] {
        assert!(body.contains(said), "{said}: {body}");
    }
    // Nothing in it ends its block.
    assert!(body.contains("````text\nPayments export"));
    assert!(!body.contains("someone at"));
    assert!(!body.contains("Not built"));
    let unbuilt = WorkOrigin {
        unbuilt: Some(UnbuiltReason::NotPrepared),
        ..origin
    };
    let body = pull_request_body(&unbuilt, "Added the export", &"b".repeat(40));
    assert!(body.starts_with("**Not built or tested here.**"));
}
