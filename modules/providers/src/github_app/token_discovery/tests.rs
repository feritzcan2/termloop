use serde_json::json;

use super::super::repository_listing::{PAGE_ITEMS, PAGES_MAX};
use super::super::test_support::{
    FakeGitHubAppApi, TEST_ACCESS_TOKEN, TEST_NOW_EPOCH_MS, answer, answer_to_ada,
};
use super::super::{GitHubAppApiFailure, GitHubAppApiMethod};
use super::*;

const TIMEOUT: Duration = Duration::from_secs(5);

fn repository(slug: &str, private: bool, push: bool) -> Value {
    json!({ "full_name": slug, "private": private, "permissions": { "pull": true, "push": push } })
}

/// GitHub listing `pages`, for a classic token when it has `scopes`.
fn github(
    pages: Vec<Option<Value>>,
    scopes: Option<&'static str>,
) -> (Arc<FakeGitHubAppApi>, GitHubAppConnection) {
    let api = FakeGitHubAppApi::new(move |request| {
        if request.path == "/user" {
            let mut user = answer_to_ada(request)?;
            user.oauth_scopes = scopes.map(str::to_owned);
            return Ok(user);
        }
        let Some((_, page)) = request
            .path
            .starts_with("/user/repos?")
            .then(|| request.path.rsplit_once("&page=").unwrap())
        else {
            return answer_to_ada(request);
        };
        match pages.get(page.parse::<usize>().unwrap() - 1) {
            Some(Some(listed)) => answer(200, listed.clone()),
            Some(None) => Err(GitHubAppApiFailure::Timeout),
            None => answer(200, json!([])),
        }
    });
    (api.clone(), GitHubAppConnection::with_api(api))
}

fn discover(app: &GitHubAppConnection) -> Result<GitHubDiscoveredToken, GitHubTokenCheckFailure> {
    app.discover_token(TEST_ACCESS_TOKEN.as_bytes().to_vec(), TIMEOUT)
}

fn full_page() -> Value {
    (0..PAGE_ITEMS)
        .map(|index| repository(&format!("acme/r{index}"), true, true))
        .collect()
}

#[test]
fn visible_is_not_writable_and_a_fine_grained_tokens_writes_are_unknown() {
    let page = json!([
        repository("acme/widgets", true, true),
        repository("acme/site", false, true),
        repository("acme/docs", false, false),
        { "full_name": "../../user", "private": true },
        { "name": "nameless" },
    ]);
    let writes = |scopes| {
        let (_, app) = github(vec![Some(page.clone())], scopes);
        discover(&app)
            .unwrap()
            .repositories()
            .iter()
            .map(|found| (found.repository.name.clone(), found.private, found.write))
            .collect::<Vec<_>>()
    };
    use GitHubPermissionState::{Missing, Unknown, Works};
    let expected = |widgets, site| {
        vec![
            ("widgets".to_owned(), true, widgets),
            ("site".to_owned(), false, site),
            ("docs".to_owned(), false, Missing),
        ]
    };
    assert_eq!(writes(None), expected(Unknown, Unknown));
    assert_eq!(writes(Some("repo, workflow")), expected(Works, Works));
    assert_eq!(writes(Some("public_repo")), expected(Missing, Works));
    assert_eq!(writes(Some("")), expected(Missing, Missing));
}

#[test]
fn a_long_listing_is_cut_and_says_so() {
    let (api, app) = github(vec![Some(full_page()); PAGES_MAX + 5], None);
    let found = discover(&app).unwrap();
    assert!(found.more());
    assert_eq!(found.repositories().len(), PAGES_MAX * PAGE_ITEMS);
    assert_eq!(api.seen().len(), 1 + PAGES_MAX);
    assert!(
        api.seen()
            .iter()
            .all(|request| request.method == GitHubAppApiMethod::Get)
    );

    // A later page that does not come cuts it too; the first one must come.
    let (_, app) = github(vec![Some(full_page()), None], None);
    let found = discover(&app).unwrap();
    assert!(found.more());
    assert_eq!(found.repositories().len(), PAGE_ITEMS);
    let (_, app) = github(vec![None], None);
    assert_eq!(
        discover(&app).err(),
        Some(GitHubTokenCheckFailure::Unreachable)
    );

    let (_, app) = github(vec![Some(full_page())], None);
    let found = discover(&app).unwrap();
    assert!(!found.more());
}

#[test]
fn a_found_token_is_stored_for_an_owner_and_never_printed() {
    let page = json!([repository("acme/widgets", true, true)]);
    let (api, app) = github(vec![Some(page)], None);
    let found = discover(&app).unwrap();
    let shown = format!("{found:?}");
    assert!(
        shown.contains("ada") && !shown.contains("invented"),
        "{shown}"
    );
    let widgets = found.repositories()[0].repository.clone();
    let stored = app
        .token_for_owner(&found, "acme", Some(&widgets), TIMEOUT)
        .unwrap();
    assert_eq!(stored.checked_repository(), Some("acme/widgets"));
    assert_eq!(stored.account().added_at_epoch_ms, TEST_NOW_EPOCH_MS);
    // GitHub says nothing about this one: stored, with nothing claimed.
    let gone = GitHubRepository::from_slug("umbrella/gone").unwrap();
    let unchecked = app
        .token_for_owner(&found, "umbrella", Some(&gone), TIMEOUT)
        .unwrap();
    assert_eq!(unchecked.checked_repository(), None);
    assert!(
        api.seen()
            .iter()
            .all(|request| !request.path.contains("invented"))
    );
}
