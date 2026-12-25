use std::sync::{Arc, Mutex};

use super::*;
use crate::CoreRuntime;

/// Answers from memory and records what it was asked.
pub(crate) struct FakeFacts {
    pub(crate) facts: Mutex<Result<PullRequestFacts, ProviderFailure>>,
    pub(crate) own_login: bool,
    pub(crate) is_private: Option<bool>,
    pub(crate) asked: Mutex<Vec<u64>>,
}

impl PullRequestFactsSource for FakeFacts {
    fn pull_request_facts(
        &self,
        repository: &GitHubRepository,
        number: u64,
        timeout: Duration,
    ) -> Result<PullRequestFacts, ProviderFailure> {
        assert!(timeout <= FACTS_REQUEST_DEADLINE);
        assert_eq!(repository.owner, "acme");
        self.asked.lock().unwrap().push(number);
        self.facts.lock().unwrap().clone()
    }

    fn repository_is_private(&self, _: &GitHubRepository, _: Duration) -> Option<bool> {
        self.is_private
    }

    fn reads_with_own_login(&self, _: &GitHubRepository, _: Duration) -> bool {
        self.own_login
    }
}

pub(crate) fn facts(description: &str) -> PullRequestFacts {
    PullRequestFacts {
        title: "Fix login".into(),
        description: description.into(),
        author: Some("writer".into()),
        base_branch: "main".into(),
        base_oid: Some("c".repeat(40)),
        head_branch: "feature/login".into(),
        draft: false,
        labels: vec![],
        is_of_the_repository: true,
        author_is_trusted: true,
        head_oid: Some("b".repeat(40)),
    }
}

pub(crate) fn install_facts(runtime: &mut CoreRuntime, own_login: bool) -> Arc<FakeFacts> {
    let source = Arc::new(FakeFacts {
        facts: Mutex::new(Ok(facts("Why and how"))),
        own_login,
        is_private: Some(true),
        asked: Mutex::default(),
    });
    runtime.playbook_evaluation.workspaces.facts_source = Some(source.clone());
    source
}

#[test]
fn a_comparison_also_asks_where_the_second_pull_request_begins() {
    let source = FakeFacts {
        facts: Mutex::new(Ok(facts(""))),
        own_login: false,
        is_private: None,
        asked: Mutex::default(),
    };
    let read = read_pull_request(Some(&source), Some("acme/widgets"), Some(7), Some(8));
    assert_eq!(*source.asked.lock().unwrap(), [7, 8]);
    assert_eq!(read.bases, [(7, "c".repeat(40)), (8, "c".repeat(40))]);
    assert!(!read.github_cli);
    *source.facts.lock().unwrap() = Err(ProviderFailure::ProviderFailure);
    let read = read_pull_request(Some(&source), Some("acme/widgets"), Some(7), None);
    assert_eq!(read.pull_request, PlaybookPullRequest::Unavailable);
    assert!(read.bases.is_empty());
}

#[test]
fn the_agents_own_gh_is_only_for_a_server_that_reads_with_it() {
    let read = |source: Option<&dyn PullRequestFactsSource>, repository| {
        read_pull_request(source, repository, None, None).github_cli
    };
    // No GitHub client at all: neither an App nor a token exists.
    assert!(read(None, Some("acme/widgets")));
    for own_login in [true, false] {
        let source = FakeFacts {
            facts: Mutex::new(Err(ProviderFailure::ProviderFailure)),
            own_login,
            is_private: Some(true),
            asked: Mutex::default(),
        };
        assert_eq!(read(Some(&source), Some("acme/widgets")), own_login);
        // Whoever reads an unknown repository is unknown too.
        assert!(!read(Some(&source), None));
        assert!(source.asked.lock().unwrap().is_empty());
    }
}

#[test]
fn a_run_is_by_members_only_when_every_pull_request_of_it_is() {
    use crate::runtime::playbook_evaluation::workspace::{
        EvaluationCommit, EvaluationWorkspaceRequest,
    };
    let head = "b".repeat(40);
    let request = |commit, number| EvaluationWorkspaceRequest {
        run_id: "run".into(),
        project_id: "project".into(),
        slot: 0,
        project_folder: "/project".into(),
        repository: Some("acme/widgets".into()),
        pull_request_number: number,
        commit,
        tracked_branches: vec![],
        target_branch: None,
        merged_as: None,
        known_bases: vec![],
    };
    let at_head = || EvaluationCommit::PullRequestHead { head: None };
    let landed = || EvaluationCommit::Landed {
        branch: "main".into(),
        commit: None,
        change: None,
    };
    let own = |commit: &str| {
        vec![OwnPullRequest {
            repository: "acme/widgets".into(),
            number: 7,
            branch: "feature/login".into(),
            commits: vec![commit.to_owned()],
        }]
    };
    let read = |change: fn(&mut PullRequestFacts)| {
        let mut said = facts("");
        change(&mut said);
        let source = FakeFacts {
            facts: Mutex::new(Ok(said)),
            own_login: false,
            is_private: None,
            asked: Mutex::default(),
        };
        read_pull_request(Some(&source), Some("acme/widgets"), Some(7), None)
    };
    let member = read(|_| {});
    assert!(member.is_by_members(&request(at_head(), Some(7)), &[], &head));
    // One that was not read, or whose number nobody knows.
    assert!(!member.is_by_members(&request(at_head(), Some(8)), &[], &head));
    assert!(!member.is_by_members(&request(at_head(), None), &[], &head));
    // Work from a tracked branch has none.
    assert!(member.is_by_members(&request(landed(), None), &[], &head));

    let fork = read(|facts| facts.is_of_the_repository = false);
    let stranger = read(|facts| facts.author_is_trusted = false);
    for read in [&fork, &stranger] {
        assert!(!read.is_by_members(&request(at_head(), Some(7)), &[], &head));
        assert!(!read.is_by_members(&request(landed(), Some(7)), &[], &head));
    }
    // GitHub calls the server's own App no member.
    let request = request(at_head(), Some(7));
    assert!(stranger.is_by_members(&request, &own(&head), &head));
    assert!(!fork.is_by_members(&request, &own(&head), &head));
    assert!(!stranger.is_by_members(&request, &own(&head), &"d".repeat(40)));
    assert!(!stranger.is_by_members(&request, &own(&"d".repeat(40)), &head));
}
