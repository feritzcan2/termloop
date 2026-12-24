//! How whoever opened a pull request signs their commits in it: the name and
//! the mail address. Only of commits GitHub itself ties to their login, so
//! somebody else's commit never names another person.

use super::*;

const MAX_COMMITS: usize = 30;
const NAME_MAX_CHARS: usize = 120;
const ADDRESS_MAX_BYTES: usize = 254;
/// GitHub's own stand-in for a hidden address. It reaches nobody.
const HIDDEN_ADDRESS: &str = "users.noreply.github.com";

#[derive(Clone, PartialEq, Eq)]
pub struct CommitAuthor {
    pub name: Option<String>,
    pub address: Option<String>,
}

/// An address is not for logs.
impl std::fmt::Debug for CommitAuthor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CommitAuthor(withheld)")
    }
}

impl GitHubClient {
    /// `None` when no commit of the pull request is surely by `login`.
    pub fn pull_request_commit_author(
        &self,
        repository: &GitHubRepository,
        number: u64,
        login: &str,
        timeout: Duration,
    ) -> Result<Option<CommitAuthor>, ProviderFailure> {
        if let Some((client, timeout)) = self.with_stored_token(repository, timeout)? {
            return client.pull_request_commit_author(repository, number, login, timeout);
        }
        let body = commit_author_body(repository, number)?;
        self.check_suppression()?;
        self.ensure_discovered(timeout)?;
        let outcome = self.run_graphql_for_owner(&repository.owner, timeout, body)?;
        let result = classify_termination(&outcome.termination, &outcome.stderr).and_then(|()| {
            if outcome.stdout_truncated || outcome.stderr_truncated {
                Err(ProviderFailure::OutputLimit)
            } else {
                parse_commit_author(login, &outcome.stdout)
            }
        });
        if let Err(failure) = &result {
            self.record_suppression(*failure, None);
        }
        result
    }
}

fn commit_author_body(
    repository: &GitHubRepository,
    number: u64,
) -> Result<Vec<u8>, ProviderFailure> {
    if !valid_slug(&repository.owner) || !valid_slug(&repository.name) || number == 0 {
        return Err(ProviderFailure::ProviderFailure);
    }
    let query = format!(
        "query TermLoopCommitAuthor($owner:String!,$name:String!){{repository(owner:$owner,name:$name){{pullRequest(number:{number}){{commits(last:{MAX_COMMITS}){{nodes{{commit{{author{{name email user{{login}}}}}}}}}}}}}}}}"
    );
    serde_json::to_vec(&json!({
        "query": query,
        "variables": { "owner": repository.owner, "name": repository.name }
    }))
    .map_err(|_| ProviderFailure::ProviderFailure)
}

fn parse_commit_author(login: &str, bytes: &[u8]) -> Result<Option<CommitAuthor>, ProviderFailure> {
    let root: Value =
        serde_json::from_slice(bytes).map_err(|_| ProviderFailure::MalformedResponse)?;
    let Some(commits) = root
        .pointer("/data/repository/pullRequest/commits/nodes")
        .and_then(Value::as_array)
    else {
        return Err(classify_graphql_errors(root.get("errors"), "repository")
            .unwrap_or(ProviderFailure::MalformedResponse));
    };
    let mut theirs = commits
        .iter()
        .rev()
        .filter_map(|commit| commit.pointer("/commit/author"))
        .filter(|author| {
            author
                .pointer("/user/login")
                .and_then(Value::as_str)
                .is_some_and(|found| found.eq_ignore_ascii_case(login))
        })
        .map(|author| CommitAuthor {
            name: text(author.get("name"), |name| {
                name.chars().count() <= NAME_MAX_CHARS
            }),
            address: text(author.get("email"), |address| {
                address.len() <= ADDRESS_MAX_BYTES
                    && address.contains('@')
                    && !address.contains(char::is_whitespace)
                    && !address.to_ascii_lowercase().ends_with(HIDDEN_ADDRESS)
            }),
        })
        .collect::<Vec<_>>();
    // The newest one that says how to reach them, else the newest.
    let best = theirs
        .iter()
        .position(|author| author.address.is_some())
        .unwrap_or(0);
    Ok((!theirs.is_empty()).then(|| theirs.swap_remove(best)))
}

fn text(value: Option<&Value>, usable: impl Fn(&str) -> bool) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty() && !text.chars().any(char::is_control) && usable(text))
        .then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(commits: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({ "data": { "repository": { "pullRequest": {
            "commits": { "nodes": commits }
        } } } }))
        .unwrap()
    }

    fn commit(login: Option<&str>, name: &str, email: &str) -> Value {
        json!({ "commit": { "author": {
            "name": name, "email": email, "user": login.map(|login| json!({ "login": login }))
        } } })
    }

    #[test]
    fn only_a_commit_of_that_login_says_who_they_are() {
        let author = parse_commit_author(
            "dana",
            &response(json!([
                commit(Some("dana"), "Dana Old", "old@acme.example"),
                commit(Some("Dana"), "Dana Kaya", "dana@acme.example"),
                commit(Some("dana"), "Dana Kaya", "1+dana@users.noreply.github.com"),
                commit(Some("octo"), "Octo", "octo@acme.example"),
                commit(None, "dana", "someone@acme.example"),
            ])),
        )
        .unwrap()
        .unwrap();
        assert_eq!(author.name.as_deref(), Some("Dana Kaya"));
        assert_eq!(author.address.as_deref(), Some("dana@acme.example"));
        assert!(!format!("{author:?}").contains("acme"));
        assert_eq!(
            parse_commit_author(
                "dana",
                &response(json!([commit(None, "dana", "d@a.example")]))
            ),
            Ok(None)
        );
    }

    #[test]
    fn a_missing_pull_request_or_number_is_refused() {
        let repository = GitHubRepository {
            owner: "acme".into(),
            name: "pay".into(),
        };
        let body = String::from_utf8(commit_author_body(&repository, 7).unwrap()).unwrap();
        assert!(body.contains("pullRequest(number:7)"));
        assert_eq!(body.matches('{').count(), body.matches('}').count());
        assert!(commit_author_body(&repository, 0).is_err());
        let gone = json!({ "data": { "repository": { "pullRequest": null } } });
        assert!(parse_commit_author("dana", &serde_json::to_vec(&gone).unwrap()).is_err());
    }
}
