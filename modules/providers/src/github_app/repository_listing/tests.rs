use super::super::test_support::{
    FakeGitHubAppApi, SeenRequest, TEST_ACCESS_TOKEN, TEST_APP_ID, answer, answer_to_ada,
    test_app_registration,
};
use super::super::{GitHubAppApiFailure, GitHubAppApiResponse};
use super::*;

const TIMEOUT: Duration = Duration::from_secs(5);
const OTHER_TOKEN: &str = "github_pat_invented-other-value";

type Answered = Result<GitHubAppApiResponse, GitHubAppApiFailure>;

fn repositories(slugs: &[&str]) -> Value {
    slugs
        .iter()
        .map(|slug| json!({ "full_name": slug, "private": !slug.ends_with("-public") }))
        .collect()
}

/// The App installed on acme (77) and octo (78); `seen` is what each bearer
/// sees, by the page's path.
fn github(seen: impl Fn(&str, &SeenRequest) -> Answered + Send + Sync + 'static) -> Setup {
    let api = FakeGitHubAppApi::new(move |request| {
        let path = request.path.as_str();
        if path.starts_with("/app/installations?") {
            return answer(
                200,
                json!([
                    { "id": 77, "account": { "login": "acme" }, "suspended_at": null },
                    { "id": 78, "account": { "login": "octo" }, "suspended_at": null },
                ]),
            );
        }
        if let Some(id) = path
            .strip_prefix("/app/installations/")
            .and_then(|rest| rest.strip_suffix("/access_tokens"))
        {
            assert_eq!(
                request.body,
                json!({ "permissions": { "metadata": "read" } })
            );
            return answer(
                201,
                json!({ "token": format!("ghs_{id}"), "expires_at": "2026-12-22T13:00:00Z" }),
            );
        }
        if path.starts_with("/user/repos?") || path.starts_with("/installation/repositories?") {
            return seen(request.bearer.as_deref().unwrap(), request);
        }
        answer_to_ada(request)
    });
    (api.clone(), GitHubAppConnection::with_api(api))
}

type Setup = (Arc<FakeGitHubAppApi>, GitHubAppConnection);

fn installed(slugs: &[&str]) -> Answered {
    answer(
        200,
        json!({ "total_count": slugs.len(), "repositories": repositories(slugs) }),
    )
}

fn store(app: &GitHubAppConnection, owner: &str, token: &str) {
    let account = super::super::GitHubTokenAccount {
        owner: owner.into(),
        login: "ada".into(),
        id: 501,
        kind: GitHubTokenKind::FineGrained,
        added_at_epoch_ms: 1,
        expires_at_epoch_ms: None,
    };
    let secret = Arc::new(SecureSecret::new(token.as_bytes().to_vec()).unwrap());
    app.use_stored_token(super::super::GitHubStoredToken::new(account, secret, None).unwrap());
}

fn names(list: &GitHubRepositoryList) -> Vec<String> {
    list.repositories
        .iter()
        .map(|seen| format!("{}/{}", seen.repository.owner, seen.repository.name))
        .collect()
}

fn token_of(owner: &str) -> GitHubRepositorySource {
    GitHubRepositorySource::Token {
        owner: Some(owner.into()),
    }
}

#[test]
fn the_app_and_every_token_are_listed_together_each_repository_once() {
    let (api, app) = github(|bearer, _| match bearer {
        "ghs_77" => installed(&["acme/widgets", "acme/site-public"]),
        "ghs_78" => installed(&["octo/engine"]),
        TEST_ACCESS_TOKEN => answer(
            200,
            repositories(&["Acme/Widgets", "acme/ledger", "elsewhere/x", "umbrella/y"]),
        ),
        _ => panic!("{bearer}"),
    });
    app.connect(&test_app_registration(TEST_APP_ID)).unwrap();
    // The same token for two owners is asked once, and lists only theirs.
    store(&app, "acme", TEST_ACCESS_TOKEN);
    store(&app, "umbrella", TEST_ACCESS_TOKEN);
    let list = app.list_repositories(TIMEOUT);
    assert_eq!(
        names(&list),
        [
            "acme/ledger",
            "acme/site-public",
            "acme/widgets",
            "octo/engine",
            "umbrella/y"
        ]
    );
    assert!(!list.repositories[1].private && list.repositories[2].private);
    assert!(!list.more && list.failures.is_empty() && list.only_public_owners.is_empty());
    let seen = api.seen();
    let asked = |start: &str| seen.iter().filter(|r| r.path.starts_with(start)).count();
    assert_eq!(asked("/user/repos?"), 1);
    assert_eq!(asked("/installation/repositories?"), 2);
}

#[test]
fn a_source_that_fails_costs_only_its_own_part() {
    let (_, app) = github(|bearer, _| match bearer {
        "ghs_77" => answer(403, json!({ "message": "No" })),
        "ghs_78" => installed(&["octo/engine"]),
        TEST_ACCESS_TOKEN => answer(401, json!({ "message": "Bad credentials" })),
        _ => Err(GitHubAppApiFailure::Timeout),
    });
    app.connect(&test_app_registration(TEST_APP_ID)).unwrap();
    store(&app, "acme", TEST_ACCESS_TOKEN);
    store(&app, "umbrella", OTHER_TOKEN);
    let list = app.list_repositories(TIMEOUT);
    assert_eq!(names(&list), ["octo/engine"]);
    let acme = GitHubRepositorySource::App {
        owner: Some("acme".into()),
    };
    assert_eq!(
        list.failures,
        [
            (acme, GitHubAppFailure::Refused),
            (token_of("acme"), GitHubAppFailure::TokenRejected),
            (token_of("umbrella"), GitHubAppFailure::Offline),
        ]
    );
    assert!(list.only_public_owners.is_empty());

    // No time left: every source says so, and nothing is asked.
    let (api, app) = github(|_, _| installed(&[]));
    store(&app, "acme", TEST_ACCESS_TOKEN);
    let list = app.list_repositories(Duration::ZERO);
    assert_eq!(api.seen().len(), 0);
    assert_eq!(list.failures.len(), 1);

    // What cannot be read is a failure, not an empty server.
    app.mark_unusable();
    app.mark_stored_tokens_unreadable();
    assert_eq!(app.list_repositories(TIMEOUT).failures.len(), 2);
}

#[test]
fn a_long_list_is_cut_and_a_late_failure_keeps_what_came_before() {
    let page = |request: &SeenRequest| -> usize {
        request
            .path
            .rsplit_once("&page=")
            .unwrap()
            .1
            .parse()
            .unwrap()
    };
    let full = |page: usize| -> Value {
        (0..PAGE_ITEMS)
            .map(|index| json!({ "full_name": format!("acme/r{page}-{index}"), "private": false }))
            .collect()
    };
    let (api, app) = github(move |_, request| answer(200, full(page(request))));
    store(&app, "acme", TEST_ACCESS_TOKEN);
    let list = app.list_repositories(TIMEOUT);
    assert!(list.more && list.failures.is_empty());
    assert_eq!(list.repositories.len(), PAGES_MAX * PAGE_ITEMS);
    assert_eq!(api.seen().len(), PAGES_MAX);
    // A private one may be among those that were not read.
    assert!(list.only_public_owners.is_empty());
    assert!(!app.stored_token_statuses()[0].only_public);

    let (_, app) = github(move |_, request| match page(request) {
        1 => answer(200, full(1)),
        _ => answer(429, Value::Null),
    });
    store(&app, "acme", TEST_ACCESS_TOKEN);
    let list = app.list_repositories(TIMEOUT);
    assert!(list.more);
    assert_eq!(list.repositories.len(), PAGE_ITEMS);
    assert_eq!(
        list.failures,
        [(token_of("acme"), GitHubAppFailure::RateLimited)]
    );
}

#[test]
fn a_token_shown_only_public_repositories_is_found_out_until_it_sees_a_private_one() {
    let approved = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let now_approved = approved.clone();
    let (api, app) = github(move |bearer, _| match bearer {
        "ghs_77" => installed(&["acme/widgets"]),
        "ghs_78" => installed(&[]),
        _ if approved.load(std::sync::atomic::Ordering::SeqCst) => {
            answer(200, repositories(&["acme/site-public", "acme/widgets"]))
        }
        _ => answer(200, repositories(&["acme/site-public", "ada/private"])),
    });
    // Loaded after a restart: nothing is claimed before GitHub was asked.
    store(&app, "acme", TEST_ACCESS_TOKEN);
    assert!(!app.stored_token_statuses()[0].only_public);
    app.refresh_token_views(TIMEOUT);
    assert!(app.stored_token_statuses()[0].only_public);
    assert_eq!(app.list_repositories(TIMEOUT).only_public_owners, ["acme"]);

    // The App sees a private one there, so the owner's list says nothing.
    app.connect(&test_app_registration(TEST_APP_ID)).unwrap();
    assert!(app.list_repositories(TIMEOUT).only_public_owners.is_empty());
    assert!(app.stored_token_statuses()[0].only_public);

    now_approved.store(true, std::sync::atomic::Ordering::SeqCst);
    app.refresh_token_views(TIMEOUT);
    assert!(!app.stored_token_statuses()[0].only_public);
    // Settled: it is not asked again.
    let asked = api.seen().len();
    app.refresh_token_views(TIMEOUT);
    assert_eq!(api.seen().len(), asked);
}

#[test]
fn a_check_against_a_public_repository_says_that_it_is_public() {
    let api = FakeGitHubAppApi::new(|request| {
        let mut response = answer_to_ada(request)?;
        if request.path == "/repos/acme/widgets" {
            let mut facts: Value = serde_json::from_slice(&response.body).unwrap();
            facts["private"] = false.into();
            response.body = zeroize::Zeroizing::new(facts.to_string().into_bytes());
        } else if request.path.starts_with("/user/repos?") {
            return answer(200, json!([]));
        }
        Ok(response)
    });
    let app = GitHubAppConnection::with_api(api);
    let widgets = GitHubRepository::from_slug("acme/widgets").unwrap();
    let token = app
        .check_token(
            "acme",
            Some(&widgets),
            TEST_ACCESS_TOKEN.as_bytes().to_vec(),
            TIMEOUT,
        )
        .unwrap();
    app.use_stored_token(token);
    let status = app.stored_token_statuses().remove(0);
    assert!(status.only_public && status.repositories[0].public);
}
