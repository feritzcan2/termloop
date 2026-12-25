//! What a pull request says about itself: its title, description, author,
//! branches, and labels. Read for one agent run, by whoever reads its
//! repository. People wrote all of it: it is returned as read, and the caller
//! must bound and clean it before showing it to anyone.

use super::*;
use crate::github_app::{AppAccess, GitHubActor};
use crate::pull_request_verdicts::valid_repository;

const LABELS_MAX: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestFacts {
    pub title: String,
    /// Empty when it has none.
    pub description: String,
    /// `None` for a deleted account.
    pub author: Option<String>,
    pub base_branch: String,
    /// The commit GitHub compares the pull request with.
    pub base_oid: Option<String>,
    pub head_branch: String,
    pub draft: bool,
    /// Empty too when this reader may not see them.
    pub labels: Vec<String>,
    /// Its branch is one of the repository itself, and not of a fork.
    pub is_of_the_repository: bool,
    /// The repository itself vouches for its author.
    pub author_is_trusted: bool,
    pub head_oid: Option<String>,
}

impl GitHubClient {
    /// Whether only people the repository lets in can read it. `None` when
    /// GitHub does not say. Blocking; never call under the core lock.
    pub fn repository_is_private(
        &self,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Option<bool> {
        let body = privacy_body(repository)?;
        let (client, timeout) = self
            .acting_on(repository, AppAccess::PullRequestRead, timeout)
            .ok()?;
        client.check_suppression().ok()?;
        client.ensure_discovered(timeout).ok()?;
        let outcome = client
            .run_graphql_for_owner(&repository.owner, timeout, body)
            .ok()?;
        parse_privacy(&outcome.stdout)
    }

    /// Whether the server's own `gh` login is who reads `repository`. False
    /// where its App or a stored token does, and while that is unknown.
    /// Blocking; never call under the core lock.
    pub fn reads_with_own_login(&self, repository: &GitHubRepository, timeout: Duration) -> bool {
        !self.app.may_act()
            || matches!(
                self.app.actor(repository, timeout),
                Ok(GitHubActor::Personal)
            )
    }

    /// Blocking; never call under the core lock.
    pub fn pull_request_facts(
        &self,
        repository: &GitHubRepository,
        number: u64,
        timeout: Duration,
    ) -> Result<PullRequestFacts, ProviderFailure> {
        let body = facts_body(repository, number)?;
        let (client, timeout) = self.acting_on(repository, AppAccess::PullRequestRead, timeout)?;
        client.check_suppression()?;
        client.ensure_discovered(timeout)?;
        let outcome = client.run_graphql_for_owner(&repository.owner, timeout, body)?;
        if outcome.stdout_truncated || outcome.stderr_truncated {
            return Err(ProviderFailure::OutputLimit);
        }
        // `gh` exits non-zero when any field errors, but still prints what it
        // got, which is enough when only the labels are closed to this reader.
        let result = parse_facts(repository, &outcome.stdout).or_else(|failure| {
            classify_termination(&outcome.termination, &outcome.stderr).and(Err(failure))
        });
        if let Err(failure) = &result {
            client.record_suppression(*failure, None);
        }
        result
    }
}

fn privacy_body(repository: &GitHubRepository) -> Option<Vec<u8>> {
    if !valid_repository(repository) {
        return None;
    }
    serde_json::to_vec(&json!({
        "query": "query TermLoopRepositoryPrivacy($owner:String!,$name:String!){repository(owner:$owner,name:$name){isPrivate}}",
        "variables": { "owner": repository.owner, "name": repository.name },
    }))
    .ok()
}

fn parse_privacy(bytes: &[u8]) -> Option<bool> {
    serde_json::from_slice::<Value>(bytes)
        .ok()?
        .pointer("/data/repository/isPrivate")?
        .as_bool()
}

fn facts_body(repository: &GitHubRepository, number: u64) -> Result<Vec<u8>, ProviderFailure> {
    if !valid_repository(repository) || number == 0 || number > i32::MAX as u64 {
        return Err(ProviderFailure::ProviderFailure);
    }
    let query = format!(
        "query TermLoopPullRequestFacts($owner:String!,$name:String!,$number:Int!){{repository(owner:$owner,name:$name){{pullRequest(number:$number){{title body isDraft baseRefName baseRefOid headRefName headRefOid isCrossRepository headRepository{{nameWithOwner}} authorAssociation author{{login}} labels(first:{LABELS_MAX}){{nodes{{name}}}}}}}}}}"
    );
    serde_json::to_vec(&json!({
        "query": query,
        "variables": {
            "owner": repository.owner,
            "name": repository.name,
            "number": number,
        },
    }))
    .map_err(|_| ProviderFailure::ProviderFailure)
}

fn parse_facts(
    repository: &GitHubRepository,
    bytes: &[u8],
) -> Result<PullRequestFacts, ProviderFailure> {
    let malformed = ProviderFailure::MalformedResponse;
    let root: Value = serde_json::from_slice(bytes).map_err(|_| malformed)?;
    let Some(node) = root
        .pointer("/data/repository/pullRequest")
        .filter(|node| node.is_object())
    else {
        // An answer about this one pull request says nothing about other
        // reads, so it is not `Unauthorized`, which would pause them all.
        return Err(
            match classify_graphql_errors(root.get("errors"), "repository") {
                Some(ProviderFailure::RateLimited) => ProviderFailure::RateLimited,
                _ => ProviderFailure::ProviderFailure,
            },
        );
    };
    let text = |name: &str| node[name].as_str().map(str::to_owned);
    Ok(PullRequestFacts {
        title: text("title").ok_or(malformed)?,
        description: text("body").ok_or(malformed)?,
        author: node["author"]["login"].as_str().map(str::to_owned),
        base_branch: text("baseRefName").ok_or(malformed)?,
        base_oid: text("baseRefOid"),
        head_branch: text("headRefName").ok_or(malformed)?,
        draft: node["isDraft"].as_bool().ok_or(malformed)?,
        labels: node["labels"]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|label| label["name"].as_str().map(str::to_owned))
            .collect(),
        // Whatever is not said is not trusted.
        is_of_the_repository: node["isCrossRepository"] == false
            && node["headRepository"]["nameWithOwner"]
                .as_str()
                .and_then(GitHubRepository::from_slug)
                .is_some_and(|head| head.same_as(repository)),
        author_is_trusted: node["authorAssociation"]
            .as_str()
            .is_some_and(|said| PullRequestAuthorAssociation::parse(said).is_trusted()),
        head_oid: text("headRefOid"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(change: impl FnOnce(&mut Value)) -> Vec<u8> {
        let mut root = json!({"data": {"repository": {"pullRequest": {
            "title": "Fix login", "body": "Why and how", "isDraft": true,
            "baseRefName": "main", "baseRefOid": "a".repeat(40), "headRefName": "feature/login",
            "author": {"login": "writer"}, "labels": {"nodes": [{"name": "bug"}]},
            "headRefOid": "b".repeat(40), "isCrossRepository": false,
            "headRepository": {"nameWithOwner": "Acme/widgets"}, "authorAssociation": "MEMBER",
        }}}});
        change(&mut root);
        serde_json::to_vec(&root).unwrap()
    }

    fn read(bytes: &[u8]) -> Result<PullRequestFacts, ProviderFailure> {
        parse_facts(&GitHubRepository::from_slug("acme/widgets").unwrap(), bytes)
    }

    #[test]
    fn who_it_comes_from_is_trusted_only_when_github_says_so() {
        let from = |change: fn(&mut Value)| {
            let facts = read(&answer(|root| {
                change(&mut root["data"]["repository"]["pullRequest"]);
            }))
            .unwrap();
            (facts.is_of_the_repository, facts.author_is_trusted)
        };
        assert_eq!(from(|_| {}), (true, true));
        assert_eq!(
            from(|node| node["isCrossRepository"] = json!(true)),
            (false, true)
        );
        assert_eq!(
            from(|node| node["headRepository"] = Value::Null),
            (false, true)
        );
        assert_eq!(
            from(|node| node["authorAssociation"] = json!("CONTRIBUTOR")),
            (true, false)
        );
        assert_eq!(
            from(|node| {
                node["isCrossRepository"] = Value::Null;
                node["authorAssociation"] = Value::Null;
            }),
            (false, false)
        );
    }

    #[test]
    fn a_repository_is_private_only_when_github_says_so() {
        let says = |text: &str| parse_privacy(text.as_bytes());
        assert_eq!(
            says(r#"{"data":{"repository":{"isPrivate":true}}}"#),
            Some(true)
        );
        assert_eq!(
            says(r#"{"data":{"repository":{"isPrivate":false}}}"#),
            Some(false)
        );
        assert_eq!(says(r#"{"data":{"repository":null}}"#), None);
        assert_eq!(says("{"), None);
    }

    #[test]
    fn a_pull_request_is_read_with_or_without_its_optional_parts() {
        let facts = read(&answer(|_| {})).unwrap();
        assert_eq!(facts.description, "Why and how");
        assert_eq!(facts.author.as_deref(), Some("writer"));
        assert_eq!(facts.labels, ["bug"]);
        assert!(facts.draft);
        // A deleted account, no text, and labels this reader may not see.
        let facts = read(&answer(|root| {
            let node = &mut root["data"]["repository"]["pullRequest"];
            node["author"] = Value::Null;
            node["body"] = json!("");
            node["labels"] = Value::Null;
            root["errors"] = json!([{
                "type": "FORBIDDEN", "path": ["repository", "pullRequest", "labels"],
            }]);
        }))
        .unwrap();
        assert_eq!((facts.author, facts.description), (None, String::new()));
        assert!(facts.labels.is_empty());
    }

    #[test]
    fn a_repository_this_reader_cannot_see_pauses_no_other_read() {
        let refused = |kind: &str| {
            read(&answer(|root| {
                root["data"]["repository"] = Value::Null;
                root["errors"] = json!([{"type": kind, "path": ["repository"]}]);
            }))
        };
        assert_eq!(refused("NOT_FOUND"), Err(ProviderFailure::ProviderFailure));
        assert_eq!(refused("FORBIDDEN"), Err(ProviderFailure::ProviderFailure));
        assert_eq!(refused("RATE_LIMITED"), Err(ProviderFailure::RateLimited));
        assert_eq!(read(b"{"), Err(ProviderFailure::MalformedResponse));
    }

    #[test]
    fn the_query_carries_the_pull_request_only_as_variables() {
        let repository = GitHubRepository::from_slug("acme/widgets").unwrap();
        let body: Value = serde_json::from_slice(&facts_body(&repository, 7).unwrap()).unwrap();
        assert!(!body["query"].as_str().unwrap().contains("acme"));
        assert_eq!(body["variables"]["number"], 7);
        assert!(facts_body(&repository, 0).is_err());
    }
}
