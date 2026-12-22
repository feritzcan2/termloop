//! The CI results given to an unattended evaluator: what GitHub holds for the
//! exact commit its workspace stands at, read by the daemon so that every
//! provider sees the same evidence. Read off the core lock as the last part
//! of preparing the workspace. Nothing here can fail an evaluation: results
//! that cannot be read in time are given as exactly that.

use std::time::Duration;

use termloop_invocation::{
    PLAYBOOK_EVALUATOR_CI_LOG_JOBS_MAX, PLAYBOOK_EVALUATOR_CI_LOG_MAX_BYTES,
    PlaybookEvaluatorCiCheck, PlaybookEvaluatorCiLog, PlaybookEvaluatorCiResults,
    PlaybookEvaluatorCiState,
};
use termloop_platform::MonotonicDeadline;
use termloop_providers::{
    CommitCheckState, CommitChecks, GitHubClient, GitHubRepository, ProviderFailure,
};

/// Everything read about CI for one evaluation, log excerpts included.
const CI_READ_DEADLINE: Duration = Duration::from_secs(20);
/// The list of checks, which matters more than any log.
const CI_CHECKS_DEADLINE: Duration = Duration::from_secs(10);
/// One job's log, so a slow one leaves time for the next.
const CI_LOG_DEADLINE: Duration = Duration::from_secs(6);

/// The reads one evaluation needs. `GitHubClient` is the real source; tests
/// use a fake. Both calls block and never run under the core lock.
pub(crate) trait CommitCiSource: Send + Sync {
    fn commit_checks(
        &self,
        repository: &GitHubRepository,
        commit_oid: &str,
        timeout: Duration,
    ) -> Result<CommitChecks, ProviderFailure>;

    fn actions_job_log_tail(
        &self,
        repository: &GitHubRepository,
        job_id: u64,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<String, ProviderFailure>;
}

impl CommitCiSource for GitHubClient {
    fn commit_checks(
        &self,
        repository: &GitHubRepository,
        commit_oid: &str,
        timeout: Duration,
    ) -> Result<CommitChecks, ProviderFailure> {
        GitHubClient::commit_checks(self, repository, commit_oid, timeout)
    }

    fn actions_job_log_tail(
        &self,
        repository: &GitHubRepository,
        job_id: u64,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<String, ProviderFailure> {
        GitHubClient::actions_job_log_tail(self, repository, job_id, max_bytes, timeout)
    }
}

/// Reads the CI results of `commit_oid` in the pull request's `repository`.
/// Blocking, for at most [`CI_READ_DEADLINE`].
pub(super) fn read_commit_ci(
    source: Option<&dyn CommitCiSource>,
    repository: Option<&str>,
    commit_oid: &str,
) -> PlaybookEvaluatorCiResults {
    let (Some(source), Some(repository), Ok(deadline)) = (
        source,
        repository.and_then(GitHubRepository::from_slug),
        MonotonicDeadline::after(CI_READ_DEADLINE),
    ) else {
        return PlaybookEvaluatorCiResults::Unavailable;
    };
    let Ok(found) = source.commit_checks(&repository, commit_oid, CI_CHECKS_DEADLINE) else {
        return PlaybookEvaluatorCiResults::Unavailable;
    };
    if found.checks.is_empty() {
        return if found.complete {
            PlaybookEvaluatorCiResults::NoneReported
        } else {
            PlaybookEvaluatorCiResults::Unavailable
        };
    }
    let mut logs_left = PLAYBOOK_EVALUATOR_CI_LOG_JOBS_MAX;
    let checks = found
        .checks
        .into_iter()
        .map(|check| {
            let state = evaluator_state(check.state);
            let failed_job = check.actions_job_id.filter(|_| {
                matches!(
                    state,
                    PlaybookEvaluatorCiState::Failed | PlaybookEvaluatorCiState::TimedOut
                )
            });
            let log = match failed_job {
                None => PlaybookEvaluatorCiLog::NotApplicable,
                Some(_) if logs_left == 0 => PlaybookEvaluatorCiLog::NotRead,
                Some(job_id) => {
                    logs_left -= 1;
                    read_log(source, &repository, job_id, deadline)
                }
            };
            PlaybookEvaluatorCiCheck {
                name: check.name,
                state,
                url: check.details_url,
                log,
            }
        })
        .collect();
    PlaybookEvaluatorCiResults::Reported {
        checks,
        complete: found.complete,
    }
}

fn read_log(
    source: &dyn CommitCiSource,
    repository: &GitHubRepository,
    job_id: u64,
    deadline: MonotonicDeadline,
) -> PlaybookEvaluatorCiLog {
    let Some(remaining) = deadline.remaining() else {
        return PlaybookEvaluatorCiLog::Unavailable;
    };
    match source.actions_job_log_tail(
        repository,
        job_id,
        PLAYBOOK_EVALUATOR_CI_LOG_MAX_BYTES,
        remaining.min(CI_LOG_DEADLINE),
    ) {
        Ok(log) if !log.trim().is_empty() => PlaybookEvaluatorCiLog::Excerpt(log),
        Ok(_) | Err(_) => PlaybookEvaluatorCiLog::Unavailable,
    }
}

fn evaluator_state(state: CommitCheckState) -> PlaybookEvaluatorCiState {
    match state {
        CommitCheckState::Passed => PlaybookEvaluatorCiState::Passed,
        CommitCheckState::Failed => PlaybookEvaluatorCiState::Failed,
        CommitCheckState::TimedOut => PlaybookEvaluatorCiState::TimedOut,
        CommitCheckState::Cancelled => PlaybookEvaluatorCiState::Cancelled,
        CommitCheckState::ActionRequired => PlaybookEvaluatorCiState::ActionRequired,
        CommitCheckState::Running => PlaybookEvaluatorCiState::Running,
        CommitCheckState::Queued => PlaybookEvaluatorCiState::Queued,
        CommitCheckState::Pending => PlaybookEvaluatorCiState::Pending,
        CommitCheckState::Skipped => PlaybookEvaluatorCiState::Skipped,
        CommitCheckState::Neutral => PlaybookEvaluatorCiState::Neutral,
        CommitCheckState::Stale => PlaybookEvaluatorCiState::Stale,
        CommitCheckState::Unknown => PlaybookEvaluatorCiState::Unknown,
    }
}

#[cfg(test)]
pub(crate) mod tests;
