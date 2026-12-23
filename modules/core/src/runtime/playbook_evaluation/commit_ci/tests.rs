use std::sync::{Arc, Mutex};

use super::*;
use crate::CoreRuntime;
use termloop_providers::CommitCheck;

const OID: &str = "0123456789abcdef0123456789abcdef01234567";

/// Answers from memory and records what it was asked.
pub(crate) struct FakeCi {
    checks: Result<CommitChecks, ProviderFailure>,
    log: Result<String, ProviderFailure>,
    pub(crate) asked: Mutex<Vec<String>>,
}

impl FakeCi {
    pub(crate) fn reporting(checks: Vec<CommitCheck>) -> Self {
        Self {
            checks: Ok(CommitChecks {
                checks,
                complete: true,
            }),
            log: Ok("3 tests failed".into()),
            asked: Mutex::default(),
        }
    }

    pub(crate) fn failing_build() -> Self {
        Self::reporting(vec![
            check("lint", CommitCheckState::Passed, Some(1)),
            check("build", CommitCheckState::Failed, Some(2)),
        ])
    }

    fn read(&self) -> PlaybookEvaluatorCiResults {
        read_commit_ci(Some(self), Some("acme/widgets"), OID)
    }
}

impl CommitCiSource for FakeCi {
    fn commit_checks(
        &self,
        repository: &GitHubRepository,
        commit_oid: &str,
        timeout: Duration,
    ) -> Result<CommitChecks, ProviderFailure> {
        assert!(timeout <= CI_READ_DEADLINE);
        self.asked.lock().unwrap().push(format!(
            "checks {}/{} {commit_oid}",
            repository.owner, repository.name
        ));
        self.checks.clone()
    }

    fn actions_job_log_tail(
        &self,
        _repository: &GitHubRepository,
        job_id: u64,
        _max_bytes: usize,
        timeout: Duration,
    ) -> Result<String, ProviderFailure> {
        assert!(timeout <= CI_LOG_DEADLINE);
        self.asked.lock().unwrap().push(format!("log {job_id}"));
        self.log.clone()
    }
}

pub(crate) fn install_ci(runtime: &mut CoreRuntime, ci: FakeCi) -> Arc<FakeCi> {
    let ci = Arc::new(ci);
    runtime.playbook_evaluation.workspaces.ci_source = Some(ci.clone());
    ci
}

fn check(name: &str, state: CommitCheckState, actions_job_id: Option<u64>) -> CommitCheck {
    CommitCheck {
        name: name.into(),
        state,
        details_url: Some("https://ci.example.com/1".into()),
        actions_job_id,
    }
}

fn logs(results: PlaybookEvaluatorCiResults) -> Vec<PlaybookEvaluatorCiLog> {
    let PlaybookEvaluatorCiResults::Reported { checks, .. } = results else {
        panic!("checks were reported");
    };
    checks.into_iter().map(|check| check.log).collect()
}

#[test]
fn only_failed_actions_jobs_get_a_log_and_only_a_few() {
    use PlaybookEvaluatorCiLog as Log;
    let excerpt = || Log::Excerpt("3 tests failed".into());
    let ci = FakeCi::reporting(vec![
        check("lint", CommitCheckState::Passed, Some(1)),
        check("build", CommitCheckState::Failed, Some(2)),
        check("jenkins", CommitCheckState::Failed, None),
        check("e2e", CommitCheckState::Running, Some(3)),
        check("slow", CommitCheckState::TimedOut, Some(4)),
        check("unit", CommitCheckState::Failed, Some(5)),
        check("docs", CommitCheckState::Failed, Some(6)),
    ]);
    assert_eq!(
        logs(ci.read()),
        [
            Log::NotApplicable,
            excerpt(),
            Log::NotApplicable,
            Log::NotApplicable,
            excerpt(),
            excerpt(),
            Log::NotRead,
        ]
    );
    assert_eq!(
        *ci.asked.lock().unwrap(),
        [
            format!("checks acme/widgets {OID}").as_str(),
            "log 2",
            "log 4",
            "log 5"
        ]
    );
}

#[test]
fn a_log_that_cannot_be_read_is_said_to_be_unavailable() {
    for log in [Err(ProviderFailure::ProviderFailure), Ok(" \n".to_owned())] {
        let mut ci = FakeCi::failing_build();
        ci.log = log;
        assert_eq!(
            logs(ci.read()),
            [
                PlaybookEvaluatorCiLog::NotApplicable,
                PlaybookEvaluatorCiLog::Unavailable
            ]
        );
    }
}

#[test]
fn nothing_reported_differs_from_nothing_read() {
    assert_eq!(
        FakeCi::reporting(vec![]).read(),
        PlaybookEvaluatorCiResults::NoneReported
    );
    for failure in [
        ProviderFailure::Timeout,
        ProviderFailure::Unauthorized,
        ProviderFailure::RateLimited,
        ProviderFailure::Offline,
    ] {
        let mut ci = FakeCi::reporting(vec![]);
        ci.checks = Err(failure);
        assert_eq!(ci.read(), PlaybookEvaluatorCiResults::Unavailable);
    }
    // Checks exist, but none could be read.
    let mut ci = FakeCi::reporting(vec![]);
    ci.checks = Ok(CommitChecks {
        checks: vec![],
        complete: false,
    });
    assert_eq!(ci.read(), PlaybookEvaluatorCiResults::Unavailable);
    // Neither a client nor a repository to ask.
    let ci = FakeCi::failing_build();
    assert_eq!(
        read_commit_ci(None, Some("acme/widgets"), OID),
        PlaybookEvaluatorCiResults::Unavailable
    );
    assert_eq!(
        read_commit_ci(Some(&ci), None, OID),
        PlaybookEvaluatorCiResults::Unavailable
    );
    assert!(ci.asked.lock().unwrap().is_empty());
}
