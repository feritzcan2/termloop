use std::sync::{Arc, Mutex};

use super::*;
use crate::CoreRuntime;

/// Answers from memory and records what it was asked.
pub(crate) struct FakeFacts {
    pub(crate) facts: Mutex<Result<PullRequestFacts, ProviderFailure>>,
    pub(crate) own_login: bool,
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
    }
}

pub(crate) fn install_facts(runtime: &mut CoreRuntime, own_login: bool) -> Arc<FakeFacts> {
    let source = Arc::new(FakeFacts {
        facts: Mutex::new(Ok(facts("Why and how"))),
        own_login,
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
            asked: Mutex::default(),
        };
        assert_eq!(read(Some(&source), Some("acme/widgets")), own_login);
        // Whoever reads an unknown repository is unknown too.
        assert!(!read(Some(&source), None));
        assert!(source.asked.lock().unwrap().is_empty());
    }
}
