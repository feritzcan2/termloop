//! The CI results GitHub holds for one commit, and the log tail of a failed
//! GitHub Actions job. Reads only.
//!
//! Every CI system reports back to the commit, as check runs or as commit
//! statuses; the commit's status check rollup carries both. Names, URLs, and
//! log text are written by whoever controls the repository or the pull
//! request: they are returned as read, and the caller must bound and clean
//! them before showing them to anyone.

use super::*;
use crate::github_app::AppAccess;
use crate::pull_request_verdicts::{full_commit_oid, valid_repository};
use termloop_platform::MonotonicDeadline;

const CHECKS_PER_PAGE: usize = 100;
/// A commit with more checks than this is reported as incomplete.
const MAX_CHECK_PAGES: usize = 3;
/// A longer job log is not read: its end, where the failure is, would be cut.
const JOB_LOG_MAX_BYTES: usize = 8 * 1024 * 1024;
/// How GitHub Actions marks an error line in a job log.
const ACTIONS_ERROR_MARKER: &str = "##[error]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitCheckState {
    Passed,
    Failed,
    TimedOut,
    Cancelled,
    ActionRequired,
    Running,
    Queued,
    /// A commit status that says only that it has no result yet.
    Pending,
    Skipped,
    Neutral,
    Stale,
    /// A state GitHub added after this was written.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitCheck {
    /// Untrusted. A GitHub Actions job is named `<workflow> / <job>`.
    pub name: String,
    pub state: CommitCheckState,
    /// Untrusted.
    pub details_url: Option<String>,
    /// Set only for a GitHub Actions job, whose log GitHub can return.
    pub actions_job_id: Option<u64>,
}

/// The checks of one commit without TermLoop's own verdict statuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitChecks {
    pub checks: Vec<CommitCheck>,
    /// False when GitHub holds checks that were not read.
    pub complete: bool,
}

struct ChecksPage {
    checks: Vec<CommitCheck>,
    complete: bool,
    next_cursor: Option<String>,
}

impl GitHubClient {
    /// Every check run and commit status GitHub holds for `commit_oid`.
    /// Blocking; never call under the core lock.
    pub fn commit_checks(
        &self,
        repository: &GitHubRepository,
        commit_oid: &str,
        timeout: Duration,
    ) -> Result<CommitChecks, ProviderFailure> {
        let (client, timeout) = self.acting_on(repository, AppAccess::CommitChecksRead, timeout)?;
        client.check_suppression()?;
        let deadline = MonotonicDeadline::after(timeout).map_err(|_| ProviderFailure::Timeout)?;
        client.ensure_discovered(timeout)?;
        collect_pages(|cursor| {
            let body = checks_body(repository, commit_oid, cursor)?;
            let remaining = deadline.remaining().ok_or(ProviderFailure::Timeout)?;
            let outcome = client.run_graphql_for_owner(&repository.owner, remaining, body)?;
            let page = classify_termination(&outcome.termination, &outcome.stderr).and_then(|()| {
                if outcome.stdout_truncated || outcome.stderr_truncated {
                    return Err(ProviderFailure::OutputLimit);
                }
                parse_checks_page(&outcome.stdout)
            });
            if let Err(failure) = &page {
                client.record_suppression(*failure, None);
            }
            page
        })
    }

    /// The end of a GitHub Actions job's log, at most `max_bytes`, up to its
    /// last error line when it marks one: the cleanup steps that follow would
    /// only push the failure out. Blocking; never call under the core lock.
    ///
    /// A failure here never suppresses other reads: a log may be expired, too
    /// large, or closed to an account that reads everything else.
    pub fn actions_job_log_tail(
        &self,
        repository: &GitHubRepository,
        job_id: u64,
        max_bytes: usize,
        timeout: Duration,
    ) -> Result<String, ProviderFailure> {
        let endpoint = job_log_endpoint(repository, job_id)?;
        let (client, timeout) = self.acting_on(repository, AppAccess::JobLogRead, timeout)?;
        client.check_suppression()?;
        let outcome = client.run_for_owner(&repository.owner, timeout, |request| {
            request.output_limit(JOB_LOG_MAX_BYTES).args([
                "api",
                "--hostname",
                GITHUB_HOST,
                "--method",
                "GET",
                endpoint.as_str(),
            ])
        })?;
        classify_termination(&outcome.termination, &outcome.stderr)?;
        if outcome.stdout_truncated {
            return Err(ProviderFailure::OutputLimit);
        }
        Ok(job_log_tail(
            &String::from_utf8_lossy(&outcome.stdout),
            max_bytes,
        ))
    }
}

/// Reads pages until the last one. A later page that fails leaves the result
/// incomplete; only a failed first page fails the read.
fn collect_pages(
    mut read: impl FnMut(Option<&str>) -> Result<ChecksPage, ProviderFailure>,
) -> Result<CommitChecks, ProviderFailure> {
    let first = read(None)?;
    let mut found = CommitChecks {
        checks: first.checks,
        complete: first.complete,
    };
    let mut cursor = first.next_cursor;
    for _ in 1..MAX_CHECK_PAGES {
        let Some(after) = cursor.take() else {
            break;
        };
        match read(Some(&after)) {
            Ok(page) => {
                found.checks.extend(page.checks);
                found.complete &= page.complete;
                cursor = page.next_cursor;
            }
            Err(_) => {
                found.complete = false;
            }
        }
    }
    found.complete &= cursor.is_none();
    Ok(found)
}

fn checks_body(
    repository: &GitHubRepository,
    commit_oid: &str,
    cursor: Option<&str>,
) -> Result<Vec<u8>, ProviderFailure> {
    if !valid_repository(repository) || !full_commit_oid(commit_oid) {
        return Err(ProviderFailure::ProviderFailure);
    }
    let query = format!(
        "query TermLoopCommitChecks($owner:String!,$name:String!,$oid:GitObjectID!,$after:String){{repository(owner:$owner,name:$name){{object(oid:$oid){{__typename ... on Commit{{statusCheckRollup{{contexts(first:{CHECKS_PER_PAGE},after:$after){{pageInfo{{hasNextPage endCursor}} nodes{{__typename ... on CheckRun{{databaseId name status conclusion detailsUrl checkSuite{{app{{slug}} workflowRun{{workflow{{name}}}}}}}} ... on StatusContext{{context state targetUrl}}}}}}}}}}}}}}}}"
    );
    serde_json::to_vec(&json!({
        "query": query,
        "variables": {
            "owner": repository.owner,
            "name": repository.name,
            "oid": commit_oid,
            "after": cursor,
        },
    }))
    .map_err(|_| ProviderFailure::ProviderFailure)
}

/// `repos/<owner>/<repo>/actions/jobs/<id>/logs`.
fn job_log_endpoint(repository: &GitHubRepository, job_id: u64) -> Result<String, ProviderFailure> {
    if !valid_repository(repository) || job_id == 0 {
        return Err(ProviderFailure::ProviderFailure);
    }
    Ok(format!(
        "repos/{}/{}/actions/jobs/{job_id}/logs",
        repository.owner, repository.name
    ))
}

/// One page. "No checks" is only ever a commit GitHub knows that has none: an
/// unknown commit, a missing field, or any error is a typed failure.
fn parse_checks_page(bytes: &[u8]) -> Result<ChecksPage, ProviderFailure> {
    let malformed = ProviderFailure::MalformedResponse;
    let root: Value = serde_json::from_slice(bytes).map_err(|_| malformed)?;
    if root
        .get("errors")
        .and_then(Value::as_array)
        .is_some_and(|errors| !errors.is_empty())
    {
        // A field this account may not read says nothing about other reads,
        // so it is not `Unauthorized`, which would pause them all.
        return Err(
            match classify_graphql_errors(root.get("errors"), "repository") {
                Some(ProviderFailure::RateLimited) => ProviderFailure::RateLimited,
                _ => ProviderFailure::ProviderFailure,
            },
        );
    }
    let commit = root
        .pointer("/data/repository/object")
        .filter(|object| object["__typename"] == "Commit")
        .ok_or(ProviderFailure::ProviderFailure)?;
    let rollup = commit.get("statusCheckRollup").ok_or(malformed)?;
    if rollup.is_null() {
        return Ok(ChecksPage {
            checks: Vec::new(),
            complete: true,
            next_cursor: None,
        });
    }
    let contexts = rollup.get("contexts").ok_or(malformed)?;
    let nodes = contexts
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or(malformed)?;
    let mut checks = Vec::new();
    let mut complete = true;
    for node in nodes {
        match node["__typename"].as_str() {
            Some("StatusContext")
                if node["context"]
                    .as_str()
                    .is_some_and(|context| context.starts_with(VERDICT_STATUS_CONTEXT_PREFIX)) => {}
            Some("StatusContext") => match status_context(node) {
                Some(check) => checks.push(check),
                None => complete = false,
            },
            Some("CheckRun") => match check_run(node) {
                Some(check) => checks.push(check),
                None => complete = false,
            },
            _ => complete = false,
        }
    }
    let has_next = contexts
        .pointer("/pageInfo/hasNextPage")
        .and_then(Value::as_bool)
        .ok_or(malformed)?;
    let next_cursor = has_next
        .then(|| contexts.pointer("/pageInfo/endCursor")?.as_str())
        .flatten()
        .map(str::to_owned);
    Ok(ChecksPage {
        checks,
        complete: complete && has_next == next_cursor.is_some(),
        next_cursor,
    })
}

fn status_context(node: &Value) -> Option<CommitCheck> {
    Some(CommitCheck {
        name: node["context"].as_str()?.to_owned(),
        state: match node["state"].as_str()? {
            "SUCCESS" => CommitCheckState::Passed,
            "FAILURE" | "ERROR" => CommitCheckState::Failed,
            "PENDING" | "EXPECTED" => CommitCheckState::Pending,
            _ => CommitCheckState::Unknown,
        },
        details_url: node["targetUrl"].as_str().map(str::to_owned),
        actions_job_id: None,
    })
}

fn check_run(node: &Value) -> Option<CommitCheck> {
    let job = node["name"].as_str()?;
    let workflow = node
        .pointer("/checkSuite/workflowRun/workflow/name")
        .and_then(Value::as_str);
    let is_actions_job =
        node.pointer("/checkSuite/app/slug").and_then(Value::as_str) == Some("github-actions");
    Some(CommitCheck {
        name: workflow.map_or_else(|| job.to_owned(), |workflow| format!("{workflow} / {job}")),
        state: match (node["status"].as_str()?, node["conclusion"].as_str()) {
            ("COMPLETED", Some(conclusion)) => match conclusion {
                "SUCCESS" => CommitCheckState::Passed,
                "FAILURE" | "STARTUP_FAILURE" => CommitCheckState::Failed,
                "TIMED_OUT" => CommitCheckState::TimedOut,
                "CANCELLED" => CommitCheckState::Cancelled,
                "ACTION_REQUIRED" => CommitCheckState::ActionRequired,
                "SKIPPED" => CommitCheckState::Skipped,
                "NEUTRAL" => CommitCheckState::Neutral,
                "STALE" => CommitCheckState::Stale,
                _ => CommitCheckState::Unknown,
            },
            ("IN_PROGRESS", _) => CommitCheckState::Running,
            ("QUEUED" | "REQUESTED" | "WAITING" | "PENDING", _) => CommitCheckState::Queued,
            _ => CommitCheckState::Unknown,
        },
        details_url: node["detailsUrl"].as_str().map(str::to_owned),
        // A job's check run has the job's own id.
        actions_job_id: node["databaseId"]
            .as_u64()
            .filter(|id| is_actions_job && *id > 0),
    })
}

/// The last lines of `log` within `max_bytes`, ending at its last error line
/// when it has one, without the timestamp and colour codes of each line.
fn job_log_tail(log: &str, max_bytes: usize) -> String {
    let is_error = |line: &str| without_timestamp(line).starts_with(ACTIONS_ERROR_MARKER);
    let skipped = log.lines().rev().position(is_error).unwrap_or(0);
    let mut kept = Vec::new();
    let mut used = 0;
    for line in log.lines().rev().skip(skipped) {
        let line = without_escape_sequences(without_timestamp(line));
        let line = line.trim_end();
        let room = max_bytes.saturating_sub(used);
        if line.len() > room {
            if kept.is_empty() {
                let mut start = line.len() - room;
                while !line.is_char_boundary(start) {
                    start += 1;
                }
                kept.push(line[start..].to_owned());
            }
            break;
        }
        used += line.len() + 1;
        kept.push(line.to_owned());
    }
    kept.reverse();
    kept.join("\n").trim().to_owned()
}

/// `line` without the `2026-01-02T03:04:05.1234567Z ` Actions puts first.
fn without_timestamp(line: &str) -> &str {
    let line = line.trim_start_matches('\u{feff}');
    match line.split_once(' ') {
        Some((stamp, rest))
            if (20..=32).contains(&stamp.len())
                && stamp.ends_with('Z')
                && stamp.as_bytes()[10] == b'T'
                && stamp.as_bytes()[0].is_ascii_digit() =>
        {
            rest
        }
        _ => line,
    }
}

/// `line` without terminal escape sequences (CSI, OSC, and two-character).
fn without_escape_sequences(line: &str) -> String {
    let mut output = String::with_capacity(line.len());
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        if character != '\u{1b}' {
            output.push(character);
            continue;
        }
        match characters.next() {
            Some('[') => {
                characters.find(|next| ('\u{40}'..='\u{7e}').contains(next));
            }
            Some(']') => {
                let mut escaped = false;
                characters.find(|next| {
                    let ended = *next == '\u{7}' || (escaped && *next == '\\');
                    escaped = *next == '\u{1b}';
                    ended
                });
            }
            _ => {}
        }
    }
    output
}

#[cfg(test)]
mod tests;
