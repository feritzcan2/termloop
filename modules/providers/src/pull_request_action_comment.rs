//! The comment a Playbook step's action posts, and finding it again.
//!
//! The comment starts with a hidden marker that carries the action's random
//! id. When a call to create it had no clear answer, the pull request's
//! comments are searched for that marker before anything is posted again.
//! Only a comment written by the identity that posts it counts: anybody who
//! can read the pull request can copy a marker.

use super::*;
use crate::github_app::{AppAccess, GitHubActor};
use crate::pull_request_verdicts::{GitHubWriteFailure, valid_repository};

const FIND_TIMEOUT: Duration = Duration::from_secs(8);
const PAGE_SIZE: usize = 100;
/// A pull request with more new comments than this cannot be searched.
const PAGES_MAX: usize = 5;
/// How far the server's clock may be ahead of GitHub's.
const CLOCK_SKEW_MS: u64 = 15 * 60_000;

/// The first line of the comment of action `id`; `None` for an id that could
/// leave the marker.
pub fn pull_request_action_marker(id: &str) -> Option<String> {
    (!id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !id.contains("--"))
    .then(|| format!("<!-- termloop-action:{id} -->"))
}

/// `YYYY-MM-DDTHH:MM:SSZ`, as GitHub's `since` takes it.
fn rfc3339(epoch_ms: u64) -> String {
    let seconds = epoch_ms / 1_000;
    let (days, time) = (seconds / 86_400, seconds % 86_400);
    // Civil date from days, counted in 400-year eras that start in March.
    let shifted = days + 719_468;
    let (era, day_of_era) = (shifted / 146_097, shifted % 146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * from_march + 2) / 5 + 1;
    let month = if from_march < 10 {
        from_march + 3
    } else {
        from_march - 9
    };
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3_600,
        time / 60 % 60,
        time % 60
    )
}

/// How many comments the page had, and the id of the one looked for.
fn parse_page(stdout: &[u8]) -> Option<(usize, Option<u64>)> {
    let page = serde_json::from_slice::<Value>(stdout).ok()?;
    let seen = usize::try_from(page["seen"].as_u64()?).ok()?;
    match &page["id"] {
        Value::Null => Some((seen, None)),
        id => Some((seen, Some(id.as_u64().filter(|id| *id > 0)?))),
    }
}

impl GitHubClient {
    /// The id of the comment that `actor` (the App or a stored token, never
    /// the personal login) wrote on the pull request with
    /// `marker` as its first line, at or after `since_epoch_ms`. `Ok(None)`
    /// only when every comment since then was looked at. Blocking; never call
    /// under the core lock.
    pub fn find_pull_request_action_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        number: u64,
        marker: &str,
        since_epoch_ms: u64,
    ) -> Result<Option<u64>, GitHubWriteFailure> {
        let plain_marker = marker
            .strip_prefix("<!-- termloop-action:")
            .and_then(|rest| rest.strip_suffix(" -->"))
            .and_then(pull_request_action_marker)
            .is_some_and(|rebuilt| rebuilt == marker);
        if !valid_repository(repository) || number == 0 || !plain_marker {
            return Err(GitHubWriteFailure::InvalidRequest);
        }
        let written_by_actor = match actor {
            GitHubActor::App(app_id) => format!(".performed_via_github_app.id == {app_id}"),
            GitHubActor::Token(account_id) => {
                format!(".performed_via_github_app == null and .user.id == {account_id}")
            }
            GitHubActor::Personal => return Err(GitHubWriteFailure::InvalidRequest),
        };
        let client = self.writing_as(actor, repository, AppAccess::CommentWrite)?;
        let endpoint = format!(
            "repos/{}/{}/issues/{number}/comments",
            repository.owner, repository.name
        );
        let since = format!(
            "since={}",
            rfc3339(since_epoch_ms.saturating_sub(CLOCK_SKEW_MS))
        );
        let filter = format!(
            "{{seen: length, id: (map(select({written_by_actor} and (.body | startswith(\"{marker}\")))) | .[0].id)}}"
        );
        for page in 1..=PAGES_MAX {
            let (seen, found) = client
                .read_comment_page(repository, &endpoint, &since, page, &filter)
                .map_err(GitHubWriteFailure::Provider)?;
            if found.is_some() || seen < PAGE_SIZE {
                return Ok(found);
            }
        }
        Err(GitHubWriteFailure::Provider(ProviderFailure::OutputLimit))
    }

    fn read_comment_page(
        &self,
        repository: &GitHubRepository,
        endpoint: &str,
        since: &str,
        page: usize,
        filter: &str,
    ) -> Result<(usize, Option<u64>), ProviderFailure> {
        self.check_suppression()?;
        self.ensure_discovered(FIND_TIMEOUT)?;
        let page_size = format!("per_page={PAGE_SIZE}");
        let page = format!("page={page}");
        let outcome = self
            .run_for_owner(&repository.owner, FIND_TIMEOUT, |request| {
                request.args([
                    "api",
                    "--hostname",
                    GITHUB_HOST,
                    "--method",
                    "GET",
                    endpoint,
                    "-f",
                    since,
                    "-f",
                    page_size.as_str(),
                    "-f",
                    page.as_str(),
                    "--jq",
                    filter,
                ])
            })
            .inspect_err(|&failure| self.record_suppression(failure, None))?;
        if let Err(failure) = classify_termination(&outcome.termination, &outcome.stderr) {
            self.record_suppression(failure, None);
            return Err(failure);
        }
        if outcome.stdout_truncated || outcome.stderr_truncated {
            return Err(ProviderFailure::OutputLimit);
        }
        parse_page(&outcome.stdout).ok_or(ProviderFailure::MalformedResponse)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_carries_only_a_plain_id() {
        assert_eq!(
            pull_request_action_marker("0a-9").as_deref(),
            Some("<!-- termloop-action:0a-9 -->")
        );
        for bad in ["", "a b", "a-->", "a--b", "a\"", "é", &"a".repeat(65)] {
            assert_eq!(pull_request_action_marker(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn times_are_what_the_parser_reads_back() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_709_210_096_000), "2024-02-29T12:34:56Z");
        for epoch_ms in [951_782_400_000, 1_797_940_800_000, 4_107_542_399_000] {
            assert_eq!(parse_rfc3339_epoch_ms(&rfc3339(epoch_ms)), Some(epoch_ms));
        }
    }

    #[test]
    fn a_page_is_counted_and_its_comment_named() {
        assert_eq!(parse_page(b"{\"seen\":3,\"id\":null}\n"), Some((3, None)));
        assert_eq!(parse_page(b"{\"seen\":1,\"id\":9}"), Some((1, Some(9))));
        for bad in [&b""[..], b"[]", b"{\"id\":1}", b"{\"seen\":1,\"id\":\"9\"}"] {
            assert_eq!(parse_page(bad), None);
        }
    }
}
