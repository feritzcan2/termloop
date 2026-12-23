//! Every pull request merged into one branch since a point in time, page by
//! page, for counting how a repository's changes travel.

use super::*;
use crate::github_app::AppAccess;
use crate::pull_request_landings::normalize_merged;

const PAGE: usize = 50;
const MAX_CURSOR_BYTES: usize = 256;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergedPullRequestList {
    /// Newest merge first.
    pub merged: Vec<MergedPullRequest>,
    /// More were merged since than were read. Those that are missing are
    /// older than `read_since_epoch_ms`.
    pub truncated: bool,
    /// Every one merged after this was read.
    pub read_since_epoch_ms: u64,
}

struct Page {
    merged: Vec<MergedPullRequest>,
    /// The oldest update on the page: whatever follows changed before it, so
    /// it was also merged before it.
    oldest_update_epoch_ms: Option<u64>,
    /// GitHub described one incompletely.
    incomplete: bool,
    next: Option<String>,
}

impl GitHubClient {
    /// The pull requests merged into `base_branch` since `since_epoch_ms`,
    /// reading at most `max_pages` of 50. Each request has its own timeout.
    pub fn list_merged_pull_requests(
        &self,
        repository: &GitHubRepository,
        base_branch: &str,
        since_epoch_ms: u64,
        max_pages: usize,
        timeout: Duration,
    ) -> Result<MergedPullRequestList, ProviderFailure> {
        collect_pages(since_epoch_ms, max_pages, |after| {
            let body = page_body(repository, base_branch, after)?;
            let (client, timeout) = self.acting_on(
                repository,
                AppAccess::PullRequestRead,
                timeout.min(Duration::from_secs(8)),
            )?;
            client.check_suppression()?;
            client.ensure_discovered(timeout)?;
            let outcome = client.run_graphql_for_owner(&repository.owner, timeout, body)?;
            let result = if outcome.stdout_truncated || outcome.stderr_truncated {
                Err(ProviderFailure::OutputLimit)
            } else {
                classify_termination(&outcome.termination, &outcome.stderr)
                    .and_then(|()| parse_page(&outcome.stdout))
            };
            if let Err(failure) = &result {
                client.record_suppression(*failure, None);
            }
            result
        })
    }
}

fn collect_pages(
    since_epoch_ms: u64,
    max_pages: usize,
    mut read: impl FnMut(Option<&str>) -> Result<Page, ProviderFailure>,
) -> Result<MergedPullRequestList, ProviderFailure> {
    let mut list = MergedPullRequestList {
        read_since_epoch_ms: since_epoch_ms,
        ..Default::default()
    };
    let mut after = None;
    for page_number in 1..=max_pages {
        let page = read(after.as_deref())?;
        list.truncated |= page.incomplete;
        for merged in page.merged {
            if merged.merged_at_epoch_ms >= since_epoch_ms
                && !list
                    .merged
                    .iter()
                    .any(|known| known.number == merged.number)
            {
                list.merged.push(merged);
            }
        }
        let passed = page
            .oldest_update_epoch_ms
            .is_none_or(|oldest| oldest < since_epoch_ms);
        after = page.next;
        if after.is_none() || passed {
            break;
        }
        if page_number == max_pages {
            list.truncated = true;
            list.read_since_epoch_ms = page.oldest_update_epoch_ms.unwrap_or(since_epoch_ms);
        }
    }
    let read_since = list.read_since_epoch_ms;
    list.merged
        .retain(|merged| merged.merged_at_epoch_ms >= read_since);
    list.merged
        .sort_by_key(|merged| std::cmp::Reverse((merged.merged_at_epoch_ms, merged.number)));
    Ok(list)
}

fn page_body(
    repository: &GitHubRepository,
    base_branch: &str,
    after: Option<&str>,
) -> Result<Vec<u8>, ProviderFailure> {
    if !valid_slug(&repository.owner)
        || !valid_slug(&repository.name)
        || !valid_tracked_base_branch(base_branch)
    {
        return Err(ProviderFailure::ProviderFailure);
    }
    let query = format!(
        "query TermLoopMergedPullRequests($owner:String!,$name:String!,$base:String!,$after:String){{repository(owner:$owner,name:$name){{pullRequests(states:MERGED,baseRefName:$base,first:{PAGE},after:$after,orderBy:{{field:UPDATED_AT,direction:DESC}}){{pageInfo{{hasNextPage endCursor}} nodes{{number state merged isCrossRepository baseRefName headRefName headRefOid headRepository{{nameWithOwner}} mergeCommit{{oid}} mergedAt updatedAt}}}}}} rateLimit{{remaining resetAt}}}}"
    );
    serde_json::to_vec(&json!({ "query": query, "variables": {
        "owner": repository.owner,
        "name": repository.name,
        "base": base_branch,
        "after": after,
    } }))
    .map_err(|_| ProviderFailure::ProviderFailure)
}

fn parse_page(bytes: &[u8]) -> Result<Page, ProviderFailure> {
    let malformed = ProviderFailure::MalformedResponse;
    let root: Value = serde_json::from_slice(bytes).map_err(|_| malformed)?;
    let data = root
        .get("data")
        .filter(|value| value.is_object())
        .ok_or(malformed)?;
    if data.pointer("/rateLimit/remaining").and_then(Value::as_u64) == Some(0) {
        return Err(ProviderFailure::RateLimited);
    }
    if let Some(failure) = classify_graphql_errors(root.get("errors"), "repository") {
        return Err(failure);
    }
    let list = data
        .pointer("/repository/pullRequests")
        .ok_or(ProviderFailure::ProviderFailure)?;
    let nodes = list
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or(malformed)?;
    let more = list
        .pointer("/pageInfo/hasNextPage")
        .and_then(Value::as_bool)
        .ok_or(malformed)?;
    let next = more
        .then(|| {
            list.pointer("/pageInfo/endCursor")
                .and_then(Value::as_str)
                .filter(|cursor| !cursor.is_empty() && cursor.len() <= MAX_CURSOR_BYTES)
                .map(str::to_owned)
                .ok_or(malformed)
        })
        .transpose()?;
    let merged = nodes
        .iter()
        .filter_map(normalize_merged)
        .collect::<Vec<_>>();
    Ok(Page {
        incomplete: merged.len() != nodes.len(),
        oldest_update_epoch_ms: nodes
            .iter()
            .filter_map(|node| parse_rfc3339_epoch_ms(node.get("updatedAt")?.as_str()?))
            .min(),
        merged,
        next,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(number: u64, merged_at: &str, updated_at: &str) -> Value {
        json!({
            "number": number, "state": "MERGED", "merged": true, "isCrossRepository": false,
            "baseRefName": "master", "headRefName": format!("pay-{number}"),
            "headRefOid": "2".repeat(40), "headRepository": { "nameWithOwner": "acme/payments" },
            "mergeCommit": { "oid": "1".repeat(40) }, "mergedAt": merged_at, "updatedAt": updated_at,
        })
    }

    fn page(nodes: Vec<Value>, next: Option<&str>) -> Vec<u8> {
        json!({ "data": {
            "repository": { "pullRequests": {
                "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next }, "nodes": nodes,
            } },
            "rateLimit": { "remaining": 4_000, "resetAt": "2026-12-20T00:00:00Z" },
        } })
        .to_string()
        .into_bytes()
    }

    fn at(text: &str) -> u64 {
        parse_rfc3339_epoch_ms(text).unwrap()
    }

    #[test]
    fn reading_stops_where_everything_older_was_merged_too_early() {
        let pages = [
            page(
                vec![
                    // Merged long ago, only commented on since.
                    node(1, "2026-01-01T00:00:00Z", "2026-12-20T00:00:00Z"),
                    node(9, "2026-12-10T00:00:00Z", "2026-12-10T00:00:00Z"),
                    node(10, "2026-12-12T00:00:00Z", "2026-12-09T00:00:00Z"),
                ],
                Some("a"),
            ),
            page(
                vec![node(8, "2026-10-01T00:00:00Z", "2026-10-01T00:00:00Z")],
                Some("b"),
            ),
        ];
        let read = |max| {
            let mut asked = Vec::new();
            let list = collect_pages(at("2026-11-01T00:00:00Z"), max, |after| {
                asked.push(after.map(str::to_owned));
                parse_page(&pages[asked.len() - 1])
            })
            .unwrap();
            (list, asked)
        };
        let (list, asked) = read(5);
        assert_eq!(asked, [None, Some("a".to_owned())]);
        assert!(!list.truncated);
        let numbers = |list: &MergedPullRequestList| {
            list.merged.iter().map(|one| one.number).collect::<Vec<_>>()
        };
        assert_eq!(numbers(&list), [10, 9]);

        let (list, _) = read(1);
        assert!(list.truncated);
        assert_eq!(list.read_since_epoch_ms, at("2026-12-09T00:00:00Z"));
        assert_eq!(numbers(&list), [10, 9]);
    }

    #[test]
    fn what_github_cannot_say_is_a_failure_or_is_marked() {
        let refused = br#"{"data":null,"errors":[{"type":"NOT_FOUND","path":["repository"]}]}"#;
        assert!(parse_page(refused).is_err());
        assert!(parse_page(b"no json").is_err());
        let mut broken = node(3, "2026-12-10T00:00:00Z", "2026-12-10T00:00:00Z");
        broken["mergeCommit"] = Value::Null;
        assert!(parse_page(&page(vec![broken], None)).unwrap().incomplete);
        let repository = GitHubRepository {
            owner: "acme".into(),
            name: "payments".into(),
        };
        assert!(page_body(&repository, "", None).is_err());
        let body = String::from_utf8(page_body(&repository, "master", Some("c")).unwrap()).unwrap();
        assert!(body.contains(r#""base":"master""#) && !body.contains("baseRefName:master"));
    }
}
