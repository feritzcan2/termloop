//! Publishing Playbook verdicts back to a GitHub pull request.
//!
//! Two writes, both through `gh api` with the request body on stdin:
//!
//! - a commit status (`POST repos/<owner>/<repo>/statuses/<sha>`), one stable
//!   context per Playbook step, so a newer verdict replaces the older one;
//! - one issue comment per pull request, created once and then updated in
//!   place by the id the caller stored (`POST .../issues/<n>/comments`,
//!   `PATCH .../issues/comments/<id>`).
//!
//! Neither is a pull-request review: an automated verdict must never be what
//! satisfies a "requires approving review" rule, so the reviews API is never
//! called. Every path segment is validated before it is formatted: owner and
//! repository slugs, a full lowercase commit id, and numeric ids. Nothing
//! else reaches a path, and the token stays in `gh`'s own environment.

use super::*;
use crate::github_accounts::repository_not_visible;
use crate::github_app::{AppAccess, GitHubActor};

pub use crate::pull_request_verdict_comment::{
    PULL_REQUEST_VERDICT_COMMENT_MAX_BYTES, VerdictCommentEvaluator, VerdictCommentFix,
    VerdictCommentStep, VerdictCommentVerdict, neutralized_text, render_verdict_comment,
};

/// Every status context TermLoop writes starts with this.
pub const VERDICT_STATUS_CONTEXT_PREFIX: &str = "termloop/";
/// GitHub truncates longer status descriptions; TermLoop never sends one.
pub const VERDICT_STATUS_DESCRIPTION_MAX_CHARS: usize = 140;
const STATUS_CONTEXT_MAX_BYTES: usize = 100;
const WRITE_TIMEOUT: Duration = Duration::from_secs(8);

/// A commit status state TermLoop writes. GitHub's `error` is never used: a
/// step that could not be checked is `failure` (blocked) or `pending`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommitStatusState {
    Pending,
    Success,
    Failure,
}

impl CommitStatusState {
    fn wire(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Success => "success",
            Self::Failure => "failure",
        }
    }
}

/// One commit status to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitStatusWrite {
    pub context: String,
    pub state: CommitStatusState,
    pub description: String,
}

/// Why a write was not done. Reads keep `ProviderFailure`; a write also
/// distinguishes a missing permission, a gone target, and a rejected body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHubWriteFailure {
    /// The account may read but not write here (HTTP 403 without a rate
    /// limit): the token lacks `repo:status` / issues write access.
    PermissionDenied,
    /// The target does not exist for this account (HTTP 404): for a comment
    /// update, someone deleted the comment.
    NotFound,
    /// GitHub refused the request body (HTTP 422).
    Rejected,
    /// A path segment or body failed validation; nothing was sent.
    InvalidRequest,
    Provider(ProviderFailure),
}

/// The stable status context of one Playbook step: `termloop/<step key>`.
/// The key is the step's stable milestone id, never its display title, so a
/// rename keeps the context and the branch-protection rule naming it. `None`
/// for a key outside `[A-Za-z0-9_-]`.
pub fn verdict_status_context(step_key: &str) -> Option<String> {
    let context = format!("{VERDICT_STATUS_CONTEXT_PREFIX}{step_key}");
    (!step_key.is_empty()
        && context.len() <= STATUS_CONTEXT_MAX_BYTES
        && step_key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    .then_some(context)
}

/// Whether `context` is one TermLoop could have written.
fn valid_status_context(context: &str) -> bool {
    context
        .strip_prefix(VERDICT_STATUS_CONTEXT_PREFIX)
        .and_then(verdict_status_context)
        .is_some_and(|rebuilt| rebuilt == context)
}

/// A status description as GitHub shows it: one line of printable text,
/// at most 140 characters.
pub fn plain_status_description(text: &str) -> String {
    let single_line = text
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .filter(|character| !crate::pull_request_verdict_comment::invisible(*character))
        .collect::<String>();
    let collapsed = single_line.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .chars()
        .take(VERDICT_STATUS_DESCRIPTION_MAX_CHARS)
        .collect()
}

pub(crate) fn full_commit_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64)
        && oid
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(crate) fn valid_repository(repository: &GitHubRepository) -> bool {
    valid_slug(&repository.owner) && valid_slug(&repository.name)
}

/// `repos/<owner>/<repo>/statuses/<sha>`.
fn status_endpoint(
    repository: &GitHubRepository,
    commit_oid: &str,
) -> Result<String, GitHubWriteFailure> {
    if !valid_repository(repository) || !full_commit_oid(commit_oid) {
        return Err(GitHubWriteFailure::InvalidRequest);
    }
    Ok(format!(
        "repos/{}/{}/statuses/{commit_oid}",
        repository.owner, repository.name
    ))
}

/// `repos/<owner>/<repo>/issues/<number>/comments`.
fn comment_create_endpoint(
    repository: &GitHubRepository,
    number: u64,
) -> Result<String, GitHubWriteFailure> {
    if !valid_repository(repository) || number == 0 {
        return Err(GitHubWriteFailure::InvalidRequest);
    }
    Ok(format!(
        "repos/{}/{}/issues/{number}/comments",
        repository.owner, repository.name
    ))
}

/// `repos/<owner>/<repo>/issues/comments/<id>`.
fn comment_update_endpoint(
    repository: &GitHubRepository,
    comment_id: u64,
) -> Result<String, GitHubWriteFailure> {
    if !valid_repository(repository) || comment_id == 0 {
        return Err(GitHubWriteFailure::InvalidRequest);
    }
    Ok(format!(
        "repos/{}/{}/issues/comments/{comment_id}",
        repository.owner, repository.name
    ))
}

fn status_body(status: &CommitStatusWrite) -> Result<Vec<u8>, GitHubWriteFailure> {
    if !valid_status_context(&status.context)
        || status.description != plain_status_description(&status.description)
    {
        return Err(GitHubWriteFailure::InvalidRequest);
    }
    serde_json::to_vec(&json!({
        "state": status.state.wire(),
        "context": status.context,
        "description": status.description,
    }))
    .map_err(|_| GitHubWriteFailure::InvalidRequest)
}

fn comment_body(body: &str) -> Result<Vec<u8>, GitHubWriteFailure> {
    if body.is_empty() || body.len() > PULL_REQUEST_VERDICT_COMMENT_MAX_BYTES {
        return Err(GitHubWriteFailure::InvalidRequest);
    }
    let bytes = serde_json::to_vec(&json!({ "body": body }))
        .map_err(|_| GitHubWriteFailure::InvalidRequest)?;
    if bytes.len() > MAX_STDIN {
        return Err(GitHubWriteFailure::InvalidRequest);
    }
    Ok(bytes)
}

/// Types a failed write from `gh api`'s exit and stderr. A rate limit is
/// checked first: GitHub answers a secondary rate limit with HTTP 403.
fn classify_write(outcome: &CommandOutcome) -> Result<(), GitHubWriteFailure> {
    if outcome.termination == (CommandTermination::Exited { code: 0 }) {
        return Ok(());
    }
    let lower = String::from_utf8_lossy(&outcome.stderr).to_ascii_lowercase();
    if lower.contains("rate limit") || lower.contains("(http 429)") {
        return Err(GitHubWriteFailure::Provider(ProviderFailure::RateLimited));
    }
    if lower.contains("(http 403)") || lower.contains("resource not accessible") {
        return Err(GitHubWriteFailure::PermissionDenied);
    }
    if repository_not_visible(outcome) {
        return Err(GitHubWriteFailure::NotFound);
    }
    if lower.contains("(http 422)") {
        return Err(GitHubWriteFailure::Rejected);
    }
    classify_termination(&outcome.termination, &outcome.stderr)
        .map_err(GitHubWriteFailure::Provider)
}

fn parse_comment_id(stdout: &[u8]) -> Result<u64, GitHubWriteFailure> {
    std::str::from_utf8(stdout)
        .ok()
        .map(str::trim)
        .filter(|text| {
            !text.is_empty() && text.len() <= 20 && text.bytes().all(|b| b.is_ascii_digit())
        })
        .and_then(|text| text.parse::<u64>().ok())
        .filter(|id| *id > 0)
        .ok_or(GitHubWriteFailure::Provider(
            ProviderFailure::MalformedResponse,
        ))
}

use termloop_platform::CommandOutcome;

impl GitHubClient {
    /// Writes one commit status as `actor`, which
    /// [`write_actor`](Self::write_actor) decided. Blocking; never call under
    /// the core lock.
    pub fn set_commit_status(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        commit_oid: &str,
        status: &CommitStatusWrite,
    ) -> Result<(), GitHubWriteFailure> {
        let endpoint = status_endpoint(repository, commit_oid)?;
        let body = status_body(status)?;
        self.writing_as(actor, repository, AppAccess::CommitStatusWrite)?
            .run_write(repository, "POST", &endpoint, body)
            .map(|_| ())
    }

    /// Creates the pull request's verdict comment and returns its id.
    pub fn create_pull_request_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        number: u64,
        body: &str,
    ) -> Result<u64, GitHubWriteFailure> {
        let endpoint = comment_create_endpoint(repository, number)?;
        let body = comment_body(body)?;
        let outcome = self
            .writing_as(actor, repository, AppAccess::CommentWrite)?
            .run_write(repository, "POST", &endpoint, body)?;
        parse_comment_id(&outcome.stdout)
    }

    /// Replaces the body of the comment `comment_id` in place.
    /// `NotFound` when the comment no longer exists.
    pub fn update_pull_request_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        comment_id: u64,
        body: &str,
    ) -> Result<(), GitHubWriteFailure> {
        let endpoint = comment_update_endpoint(repository, comment_id)?;
        let body = comment_body(body)?;
        let outcome = self
            .writing_as(actor, repository, AppAccess::CommentWrite)?
            .run_write(repository, "PATCH", &endpoint, body)?;
        parse_comment_id(&outcome.stdout).map(|_| ())
    }

    fn run_write(
        &self,
        repository: &GitHubRepository,
        method: &'static str,
        endpoint: &str,
        body: Vec<u8>,
    ) -> Result<CommandOutcome, GitHubWriteFailure> {
        self.check_suppression()
            .map_err(GitHubWriteFailure::Provider)?;
        self.ensure_discovered(WRITE_TIMEOUT)
            .map_err(GitHubWriteFailure::Provider)?;
        let outcome = self
            .run_for_owner(&repository.owner, WRITE_TIMEOUT, |request| {
                request
                    .args([
                        "api",
                        "--hostname",
                        GITHUB_HOST,
                        "--method",
                        method,
                        endpoint,
                        "--input",
                        "-",
                        "--jq",
                        ".id",
                    ])
                    .stdin(body.clone())
            })
            .map_err(|failure| {
                self.record_suppression(failure, None);
                GitHubWriteFailure::Provider(failure)
            })?;
        if let Err(failure) = classify_write(&outcome) {
            // Only what also stops reads is suppressed: a missing write
            // permission must never silence the read path.
            if let GitHubWriteFailure::Provider(
                provider @ (ProviderFailure::RateLimited | ProviderFailure::Unauthorized),
            ) = failure
            {
                self.record_suppression(provider, None);
            }
            return Err(failure);
        }
        if outcome.stdout_truncated || outcome.stderr_truncated {
            return Err(GitHubWriteFailure::Provider(ProviderFailure::OutputLimit));
        }
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "0123456789abcdef0123456789abcdef01234567";

    fn repository() -> GitHubRepository {
        GitHubRepository {
            owner: "acme".into(),
            name: "widgets".into(),
        }
    }

    fn outcome(code: i32, stderr: &str) -> CommandOutcome {
        CommandOutcome {
            termination: CommandTermination::Exited { code },
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
            stdout_truncated: false,
            stderr_truncated: false,
        }
    }

    #[test]
    fn contexts_are_one_stable_safe_name_per_step_key() {
        assert_eq!(
            verdict_status_context("code-review_2").as_deref(),
            Some("termloop/code-review_2")
        );
        for bad in [
            "",
            "code review",
            "a/b",
            "../x",
            "x\n",
            "é",
            &"a".repeat(92),
        ] {
            assert_eq!(verdict_status_context(bad), None, "{bad:?}");
        }
        assert!(valid_status_context("termloop/review"));
        assert!(!valid_status_context("other/review"));
        assert!(!valid_status_context("termloop/re view"));
    }

    #[test]
    fn every_path_segment_is_validated_before_it_is_formatted() {
        assert_eq!(
            status_endpoint(&repository(), OID).unwrap(),
            format!("repos/acme/widgets/statuses/{OID}")
        );
        let sha256 = "a".repeat(64);
        assert!(status_endpoint(&repository(), &sha256).is_ok());
        for bad_oid in [
            "",
            "HEAD",
            "0123456",
            &OID.to_uppercase(),
            &format!("{OID}0"),
            "../../../../user",
            &format!("{}?x=1", &OID[..39]),
        ] {
            assert_eq!(
                status_endpoint(&repository(), bad_oid),
                Err(GitHubWriteFailure::InvalidRequest),
                "{bad_oid:?}"
            );
        }
        for (owner, name) in [
            ("acme/evil", "widgets"),
            ("..", "widgets"),
            ("acme", "wid gets"),
            ("acme", "widgets?per_page=1"),
            ("", "widgets"),
            ("acme", "w%2Fx"),
        ] {
            let repository = GitHubRepository {
                owner: owner.into(),
                name: name.into(),
            };
            assert!(status_endpoint(&repository, OID).is_err(), "{owner}/{name}");
            assert!(comment_create_endpoint(&repository, 7).is_err());
            assert!(comment_update_endpoint(&repository, 9).is_err());
        }
        assert_eq!(
            comment_create_endpoint(&repository(), 7).unwrap(),
            "repos/acme/widgets/issues/7/comments"
        );
        assert_eq!(
            comment_update_endpoint(&repository(), 123_456_789).unwrap(),
            "repos/acme/widgets/issues/comments/123456789"
        );
        assert!(comment_create_endpoint(&repository(), 0).is_err());
        assert!(comment_update_endpoint(&repository(), 0).is_err());
    }

    #[test]
    fn bodies_are_json_on_stdin_with_only_valid_fields() {
        let status = CommitStatusWrite {
            context: "termloop/review".into(),
            state: CommitStatusState::Success,
            description: "Passed".into(),
        };
        let body: Value = serde_json::from_slice(&status_body(&status).unwrap()).unwrap();
        assert_eq!(
            body,
            json!({"state":"success","context":"termloop/review","description":"Passed"})
        );
        let mut bad = status.clone();
        bad.context = "ci/other".into();
        assert!(status_body(&bad).is_err());
        let mut bad = status;
        bad.description = "two\nlines".into();
        assert!(status_body(&bad).is_err());
        // A quote or newline in the comment is JSON-escaped, never shell text.
        let body: Value =
            serde_json::from_slice(&comment_body("a \"quoted\"\n$(rm -rf)").unwrap()).unwrap();
        assert_eq!(body["body"], "a \"quoted\"\n$(rm -rf)");
        assert!(comment_body("").is_err());
        assert!(comment_body(&"x".repeat(PULL_REQUEST_VERDICT_COMMENT_MAX_BYTES + 1)).is_err());
    }

    #[test]
    fn descriptions_are_one_bounded_plain_line() {
        assert_eq!(plain_status_description("  a\nb\tc\u{202e}d  "), "a b cd");
        assert_eq!(
            plain_status_description(&"é".repeat(200)).chars().count(),
            VERDICT_STATUS_DESCRIPTION_MAX_CHARS
        );
    }

    #[test]
    fn write_failures_stay_typed() {
        assert_eq!(classify_write(&outcome(0, "")), Ok(()));
        assert_eq!(
            classify_write(&outcome(
                1,
                "gh: Resource not accessible by integration (HTTP 403)"
            )),
            Err(GitHubWriteFailure::PermissionDenied)
        );
        assert_eq!(
            classify_write(&outcome(
                1,
                "gh: You have exceeded a secondary rate limit (HTTP 403)"
            )),
            Err(GitHubWriteFailure::Provider(ProviderFailure::RateLimited))
        );
        assert_eq!(
            classify_write(&outcome(1, "gh: Not Found (HTTP 404)")),
            Err(GitHubWriteFailure::NotFound)
        );
        assert_eq!(
            classify_write(&outcome(1, "gh: Validation Failed (HTTP 422)")),
            Err(GitHubWriteFailure::Rejected)
        );
        assert_eq!(
            classify_write(&outcome(1, "gh: Bad credentials (HTTP 401)")),
            Err(GitHubWriteFailure::Provider(ProviderFailure::Unauthorized))
        );
        assert_eq!(
            classify_write(&outcome(1, "dial tcp: connection refused")),
            Err(GitHubWriteFailure::Provider(ProviderFailure::Offline))
        );
    }

    #[test]
    fn a_created_comment_id_is_a_positive_number() {
        assert_eq!(parse_comment_id(b"1234567\n"), Ok(1_234_567));
        for bad in [
            &b""[..],
            b"0",
            b"-1",
            b"12a",
            b"null",
            b"99999999999999999999999",
        ] {
            assert!(parse_comment_id(bad).is_err(), "{bad:?}");
        }
    }
}
