//! What can stop a pull request from being ready: failed CI on its head, a
//! conflict with its base, and review feedback nobody settled.
//!
//! One GraphQL request asks about several pull requests by number. Everybody
//! may comment on a public repository, so only feedback of an owner, member,
//! or collaborator is ever returned, and never that of a bot: an App's own
//! words are not feedback. Text is asked for separately, by the ids of such
//! feedback alone, so a stranger's words are never even read and cannot crowd
//! out the ones that count.

use super::*;
use crate::github_app::AppAccess;
use crate::pull_request_verdicts::valid_repository;

/// Most pull requests one request asks about.
pub const MAX_WATCHED_PULL_REQUESTS: usize = 10;
/// Most pieces of feedback whose text one request asks for.
pub const MAX_FEEDBACK_TEXTS: usize = 20;
const NODES_MAX: usize = 100;
/// The newest comments of one conversation.
const THREAD_COMMENTS_MAX: usize = 5;
const FEEDBACK_ID_MAX_BYTES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchedPullRequest {
    pub number: u64,
    /// False once it is merged or closed.
    pub open: bool,
    /// The commit `failed_checks` are about.
    pub head_oid: Option<String>,
    /// `None` while GitHub is still working it out.
    pub conflicting: Option<bool>,
    pub failed_checks: Vec<FailedCheck>,
    pub feedback: Vec<ReviewFeedback>,
}

/// A check that ended red. TermLoop's own verdict statuses are never one, nor
/// is a check that is running again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedCheck {
    /// Untrusted.
    pub name: String,
    pub failed_at_epoch_ms: u64,
}

/// One unsettled piece of feedback of somebody the repository trusts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewFeedback {
    /// GitHub's id, to ask for its text.
    pub id: String,
    pub kind: ReviewFeedbackKind,
    pub author: String,
    pub given_at_epoch_ms: u64,
    /// The commented file. Untrusted.
    pub path: Option<String>,
    pub line: Option<u64>,
    /// The pull request's author answering in a conversation: context for the
    /// feedback above it, not feedback.
    pub author_reply: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewFeedbackKind {
    /// The reviewer's latest review still asks for changes.
    ChangesRequested,
    /// A comment in a conversation on the code that is not resolved.
    Comment,
}

impl GitHubClient {
    /// The state of each of `numbers`; one GitHub does not know is left out.
    /// Blocking; never call under the core lock.
    pub fn watched_pull_requests(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
        timeout: Duration,
    ) -> Result<Vec<WatchedPullRequest>, ProviderFailure> {
        let body = watch_body(repository, numbers)?;
        self.watch_request(repository, body, timeout, |bytes, now| {
            parse_watched(numbers, bytes, now)
        })
    }

    /// The text of feedback [`Self::watched_pull_requests`] returned, by id.
    /// Untrusted. Blocking; never call under the core lock.
    pub fn review_feedback_texts(
        &self,
        repository: &GitHubRepository,
        ids: &[String],
        timeout: Duration,
    ) -> Result<Vec<(String, String)>, ProviderFailure> {
        let body = texts_body(repository, ids)?;
        self.watch_request(repository, body, timeout, parse_texts)
    }

    fn watch_request<T>(
        &self,
        repository: &GitHubRepository,
        body: Vec<u8>,
        timeout: Duration,
        parse: impl FnOnce(&[u8], u64) -> Result<T, (ProviderFailure, Option<u64>)>,
    ) -> Result<T, ProviderFailure> {
        // The same reads as a listing of open pull requests: with checks.
        let (client, timeout) = self.acting_on(repository, AppAccess::PullRequestList, timeout)?;
        client.check_suppression()?;
        let result = client
            .ensure_discovered(timeout)
            .and_then(|()| client.run_graphql_for_owner(&repository.owner, timeout, body))
            .map_err(|failure| (failure, None))
            .and_then(|outcome| {
                if outcome.stdout_truncated || outcome.stderr_truncated {
                    return Err((ProviderFailure::OutputLimit, None));
                }
                let parsed = parse(&outcome.stdout, termloop_platform::current_epoch_ms());
                match classify_termination(&outcome.termination, &outcome.stderr) {
                    Ok(()) => parsed,
                    // `gh` exits non-zero when any alias errors, but still
                    // prints the document.
                    Err(failure) => match (&outcome.termination, parsed) {
                        (CommandTermination::Exited { .. }, Ok(parsed)) => Ok(parsed),
                        (
                            CommandTermination::Exited { .. },
                            Err((ProviderFailure::RateLimited, retry_after)),
                        ) => Err((ProviderFailure::RateLimited, retry_after)),
                        _ => Err((failure, None)),
                    },
                }
            });
        if let Err((failure, retry_after)) = &result {
            client.record_suppression(*failure, *retry_after);
        }
        result.map_err(|(failure, _)| failure)
    }
}

fn watch_body(repository: &GitHubRepository, numbers: &[u64]) -> Result<Vec<u8>, ProviderFailure> {
    if !valid_repository(repository)
        || numbers.is_empty()
        || numbers.len() > MAX_WATCHED_PULL_REQUESTS
        || numbers
            .iter()
            .any(|&number| number == 0 || number > i32::MAX as u64)
    {
        return Err(ProviderFailure::ProviderFailure);
    }
    let declarations = (0..numbers.len())
        .map(|index| format!(",$n{index}:Int!"))
        .collect::<String>();
    let aliases = (0..numbers.len())
        .map(|index| format!("n{index}:pullRequest(number:$n{index}){{...TermLoopWatched}}"))
        .collect::<String>();
    let author = "author{__typename login} authorAssociation";
    let query = format!(
        "query TermLoopWatchedPullRequests($owner:String!,$name:String!{declarations}){{repository(owner:$owner,name:$name){{{aliases}}} rateLimit{{remaining resetAt}}}} fragment TermLoopWatched on PullRequest{{state headRefOid mergeable author{{login}} latestOpinionatedReviews(first:{NODES_MAX}){{nodes{{id state submittedAt {author}}}}} reviewThreads(last:{NODES_MAX}){{nodes{{isResolved path line comments(last:{THREAD_COMMENTS_MAX}){{nodes{{id createdAt pullRequestReview{{submittedAt}} replyTo{{id}} {author}}}}}}}}} commits(last:1){{nodes{{commit{{oid statusCheckRollup{{contexts(first:{NODES_MAX}){{nodes{{__typename ... on CheckRun{{name status conclusion completedAt checkSuite{{workflowRun{{workflow{{name}}}}}}}} ... on StatusContext{{context state createdAt}}}}}}}}}}}}}}}}"
    );
    let mut variables = serde_json::Map::new();
    variables.insert("owner".into(), json!(repository.owner));
    variables.insert("name".into(), json!(repository.name));
    for (index, number) in numbers.iter().enumerate() {
        variables.insert(format!("n{index}"), json!(number));
    }
    serde_json::to_vec(&json!({ "query": query, "variables": variables }))
        .map_err(|_| ProviderFailure::ProviderFailure)
}

fn texts_body(repository: &GitHubRepository, ids: &[String]) -> Result<Vec<u8>, ProviderFailure> {
    if !valid_repository(repository) || ids.is_empty() || ids.len() > MAX_FEEDBACK_TEXTS {
        return Err(ProviderFailure::ProviderFailure);
    }
    let query = "query TermLoopReviewFeedback($ids:[ID!]!){nodes(ids:$ids){__typename ... on PullRequestReview{id body} ... on PullRequestReviewComment{id body}} rateLimit{remaining resetAt}}";
    serde_json::to_vec(&json!({ "query": query, "variables": { "ids": ids } }))
        .map_err(|_| ProviderFailure::ProviderFailure)
}

/// The answer's `data`, unless GitHub says its limit is used up.
fn answered(bytes: &[u8], now: u64) -> Result<Value, (ProviderFailure, Option<u64>)> {
    let malformed = (ProviderFailure::MalformedResponse, None);
    let mut root: Value = serde_json::from_slice(bytes).map_err(|_| malformed)?;
    // A pull request GitHub does not know is only left out.
    if let Some(errors) = root.get_mut("errors").and_then(Value::as_array_mut) {
        errors.retain(|error| {
            error
                .get("path")
                .and_then(Value::as_array)
                .is_none_or(|path| path.len() != 2 || path[0] != "repository")
        });
    }
    if let Some(failure) = classify_graphql_errors(root.get("errors"), "repository") {
        // A field this account may not read says nothing about other reads,
        // so it is not `Unauthorized`, which would pause them all.
        return Err((
            match failure {
                ProviderFailure::RateLimited => failure,
                _ => ProviderFailure::ProviderFailure,
            },
            None,
        ));
    }
    let data = root
        .get_mut("data")
        .map(Value::take)
        .filter(Value::is_object)
        .ok_or(malformed)?;
    if data.pointer("/rateLimit/remaining").and_then(Value::as_u64) == Some(0) {
        let retry_after = data
            .pointer("/rateLimit/resetAt")
            .and_then(Value::as_str)
            .and_then(parse_rfc3339_epoch_ms)
            .map(|reset| {
                now.saturating_add(reset.saturating_sub(now).clamp(60_000, 30 * 60 * 1_000))
            });
        return Err((ProviderFailure::RateLimited, retry_after));
    }
    Ok(data)
}

fn parse_watched(
    numbers: &[u64],
    bytes: &[u8],
    now: u64,
) -> Result<Vec<WatchedPullRequest>, (ProviderFailure, Option<u64>)> {
    let data = answered(bytes, now)?;
    let repository = data
        .get("repository")
        .filter(|repository| repository.is_object())
        .ok_or((ProviderFailure::ProviderFailure, None))?;
    Ok(numbers
        .iter()
        .enumerate()
        .filter_map(|(index, number)| watched(*number, &repository[format!("n{index}")]))
        .collect())
}

fn watched(number: u64, node: &Value) -> Option<WatchedPullRequest> {
    let pull_request_author = node["author"]["login"].as_str();
    let commit = &node["commits"]["nodes"][0]["commit"];
    let head_oid = node["headRefOid"].as_str()?.to_ascii_lowercase();
    let head_is_listed = commit["oid"]
        .as_str()
        .is_some_and(|oid| oid.eq_ignore_ascii_case(&head_oid));
    Some(WatchedPullRequest {
        number,
        open: node["state"].as_str()? == "OPEN",
        conflicting: match node["mergeable"].as_str() {
            Some("CONFLICTING") => Some(true),
            Some("MERGEABLE") => Some(false),
            _ => None,
        },
        failed_checks: if head_is_listed {
            failed_checks(nodes(&commit["statusCheckRollup"]["contexts"]))
        } else {
            Vec::new()
        },
        head_oid: Some(head_oid),
        feedback: feedback(node, pull_request_author),
    })
}

fn nodes(connection: &Value) -> &[Value] {
    connection["nodes"].as_array().map_or(&[], Vec::as_slice)
}

fn failed_checks(contexts: &[Value]) -> Vec<FailedCheck> {
    enum State {
        Failed(u64),
        Pending,
        Other,
    }
    let time = |value: &Value| value.as_str().and_then(parse_rfc3339_epoch_ms);
    let checks = contexts
        .iter()
        .filter_map(|node| {
            if node["__typename"] == "StatusContext" {
                let name = node["context"].as_str()?;
                if name.starts_with(VERDICT_STATUS_CONTEXT_PREFIX) {
                    return None;
                }
                let state = match node["state"].as_str()? {
                    "FAILURE" | "ERROR" => State::Failed(time(&node["createdAt"])?),
                    "PENDING" | "EXPECTED" => State::Pending,
                    _ => State::Other,
                };
                return Some((name.to_owned(), state));
            }
            let job = node["name"].as_str()?;
            let name = node
                .pointer("/checkSuite/workflowRun/workflow/name")
                .and_then(Value::as_str)
                .map_or_else(|| job.to_owned(), |workflow| format!("{workflow} / {job}"));
            let state = match (node["status"].as_str()?, node["conclusion"].as_str()) {
                ("COMPLETED", Some("FAILURE" | "TIMED_OUT" | "STARTUP_FAILURE")) => {
                    State::Failed(time(&node["completedAt"])?)
                }
                ("COMPLETED", _) => State::Other,
                _ => State::Pending,
            };
            Some((name, state))
        })
        .collect::<Vec<_>>();
    checks
        .iter()
        .filter_map(|(name, state)| {
            let State::Failed(failed_at_epoch_ms) = state else {
                return None;
            };
            let runs_again = checks
                .iter()
                .any(|(other, state)| other == name && matches!(state, State::Pending));
            (!runs_again).then(|| FailedCheck {
                name: name.clone(),
                failed_at_epoch_ms: *failed_at_epoch_ms,
            })
        })
        .collect()
}

/// The login of an author whose words count.
fn trusted_author(node: &Value) -> Option<&str> {
    let association = PullRequestAuthorAssociation::parse(node["authorAssociation"].as_str()?);
    (association.is_trusted() && node["author"]["__typename"] == "User")
        .then(|| node["author"]["login"].as_str())
        .flatten()
}

fn feedback(node: &Value, pull_request_author: Option<&str>) -> Vec<ReviewFeedback> {
    let item = |node: &Value, kind, at: &Value| {
        Some(ReviewFeedback {
            id: node["id"]
                .as_str()
                .filter(|id| id.len() <= FEEDBACK_ID_MAX_BYTES)?
                .to_owned(),
            kind,
            author: trusted_author(node)?.to_owned(),
            given_at_epoch_ms: at.as_str().and_then(parse_rfc3339_epoch_ms)?,
            path: None,
            line: None,
            author_reply: false,
        })
    };
    let reviews = nodes(&node["latestOpinionatedReviews"])
        .iter()
        .filter(|review| review["state"] == "CHANGES_REQUESTED")
        .filter_map(|review| {
            item(
                review,
                ReviewFeedbackKind::ChangesRequested,
                &review["submittedAt"],
            )
        });
    let comments = nodes(&node["reviewThreads"])
        .iter()
        .filter(|thread| thread["isResolved"] == false)
        .flat_map(|thread| {
            nodes(&thread["comments"]).iter().filter_map(|comment| {
                // Written in a review, it is seen only once that is submitted,
                // which can be long after it was typed.
                let at = comment
                    .pointer("/pullRequestReview/submittedAt")
                    .filter(|at| at.is_string())
                    .unwrap_or(&comment["createdAt"]);
                let mut found = item(comment, ReviewFeedbackKind::Comment, at)?;
                found.path = thread["path"].as_str().map(str::to_owned);
                found.line = thread["line"].as_u64();
                found.author_reply = !comment["replyTo"].is_null()
                    && Some(found.author.as_str()) == pull_request_author;
                Some(found)
            })
        });
    reviews.chain(comments).collect()
}

/// `(id, body)` of each text.
type FeedbackTexts = Vec<(String, String)>;

fn parse_texts(bytes: &[u8], now: u64) -> Result<FeedbackTexts, (ProviderFailure, Option<u64>)> {
    let data = answered(bytes, now)?;
    Ok(nodes(&data)
        .iter()
        .filter_map(|node| {
            Some((
                node["id"].as_str()?.to_owned(),
                node["body"].as_str()?.to_owned(),
            ))
        })
        .collect())
}

#[cfg(test)]
mod tests;
