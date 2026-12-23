use serde_json::json;

use super::super::test_support::{
    FakeGitHubAppApi, SeenRequest, TEST_ACCESS_TOKEN, TEST_NOW_EPOCH_MS, answer, answer_to_ada,
};
use super::*;
use crate::GitHubAppContentsAccess;

const TIMEOUT: Duration = Duration::from_secs(5);

type Answered = Result<GitHubAppApiResponse, GitHubAppApiFailure>;

fn widgets() -> GitHubRepository {
    GitHubRepository::from_slug("acme/widgets").unwrap()
}

/// `special` answers first; `None` leaves it to the usual GitHub.
fn github(
    special: impl Fn(&SeenRequest) -> Option<Answered> + Send + Sync + 'static,
) -> (Arc<FakeGitHubAppApi>, GitHubAppConnection) {
    let api = FakeGitHubAppApi::new(move |request| {
        special(request).unwrap_or_else(|| answer_to_ada(request))
    });
    (api.clone(), GitHubAppConnection::with_api(api))
}

fn check(app: &GitHubAppConnection) -> Result<GitHubStoredToken, GitHubTokenCheckFailure> {
    app.check_token(
        "acme",
        Some(&widgets()),
        TEST_ACCESS_TOKEN.as_bytes().to_vec(),
        TIMEOUT,
    )
}

fn states(app: &GitHubAppConnection) -> Vec<(GitHubTokenPermission, &'static str)> {
    app.use_stored_token(check(app).unwrap());
    let status = app.stored_token_statuses().remove(0);
    let (repository, permissions) = &status.repositories[0];
    assert_eq!(repository, "acme/widgets");
    permissions
        .iter()
        .map(|row| {
            let word = match (row.access, row.state) {
                (GitHubPermissionAccess::Read, GitHubPermissionState::Works) => "reads",
                (GitHubPermissionAccess::Read, GitHubPermissionState::Missing) => "no read",
                (GitHubPermissionAccess::Read, GitHubPermissionState::Unknown) => "read?",
                (GitHubPermissionAccess::Write, GitHubPermissionState::Works) => "writes",
                (GitHubPermissionAccess::Write, GitHubPermissionState::Missing) => "no write",
                (GitHubPermissionAccess::Write, GitHubPermissionState::Unknown) => "write?",
            };
            (row.permission, word)
        })
        .collect()
}

use GitHubTokenPermission::{Actions, Checks, CommitStatuses, Contents, PullRequests, Workflows};

#[test]
fn a_fine_grained_tokens_writes_stay_unknown_and_nothing_is_written_to_find_out() {
    let (api, app) = github(|request| {
        (request.path == "/user").then(|| {
            let mut user = answer_to_ada(request)?;
            user.token_expiration = Some("2027-01-21 12:00:00 UTC".into());
            Ok(user)
        })
    });
    assert_eq!(
        states(&app),
        [
            (Contents, "reads"),
            (Contents, "write?"),
            (PullRequests, "reads"),
            (PullRequests, "write?"),
            (CommitStatuses, "reads"),
            (CommitStatuses, "write?"),
            (Checks, "reads"),
            (Actions, "reads"),
            (Workflows, "write?"),
        ]
    );
    let status = app.stored_token_statuses().remove(0);
    assert_eq!(
        status.account,
        GitHubTokenAccount {
            owner: "acme".into(),
            login: "ada".into(),
            id: 501,
            kind: GitHubTokenKind::FineGrained,
            added_at_epoch_ms: TEST_NOW_EPOCH_MS,
            expires_at_epoch_ms: Some(TEST_NOW_EPOCH_MS + 30 * 86_400_000),
        }
    );
    assert!(api.seen().iter().all(|request| {
        request.method == GitHubAppApiMethod::Get
            && request.bearer.as_deref() == Some(TEST_ACCESS_TOKEN)
            && !request.path.contains("invented")
    }));
}

#[test]
fn missing_permissions_are_named_one_by_one() {
    let (_, app) = github(|request| {
        ["/actions/runs", "/check-runs", "/pulls"]
            .iter()
            .any(|part| request.path.contains(part))
            .then(|| {
                answer(
                    403,
                    json!({ "message": "Resource not accessible by personal access token" }),
                )
            })
    });
    assert_eq!(
        states(&app),
        [
            (Contents, "reads"),
            (Contents, "write?"),
            (PullRequests, "no read"),
            (PullRequests, "no write"),
            (CommitStatuses, "reads"),
            (CommitStatuses, "write?"),
            (Checks, "no read"),
            (Actions, "no read"),
            (Workflows, "write?"),
        ]
    );
}

#[test]
fn an_account_that_may_not_push_misses_every_push_permission() {
    let (_, app) = github(|request| {
        (request.path == "/repos/acme/widgets").then(|| {
            answer(
                200,
                json!({ "private": true, "archived": false, "permissions": { "push": false } }),
            )
        })
    });
    let states = states(&app);
    assert_eq!(states[1], (Contents, "no write"));
    assert_eq!(states[3], (PullRequests, "write?"));
    assert_eq!(states[5], (CommitStatuses, "no write"));
    assert_eq!(states[8], (Workflows, "no write"));
}

#[test]
fn a_classic_tokens_scopes_decide_its_writes() {
    let with_scopes = |scopes: &'static str| {
        let (_, app) = github(move |request| {
            (request.path == "/user").then(|| {
                let mut user = answer_to_ada(request)?;
                user.oauth_scopes = Some(scopes.into());
                Ok(user)
            })
        });
        let states = states(&app);
        assert_eq!(
            app.stored_token_statuses()[0].account.kind,
            GitHubTokenKind::Classic
        );
        [1, 3, 5, 8].map(|index: usize| states[index].1)
    };
    assert_eq!(
        with_scopes("read:org, repo"),
        ["writes", "writes", "writes", "no write"]
    );
    assert_eq!(with_scopes("repo, workflow"), ["writes"; 4]);
    // The repository is private.
    assert_eq!(with_scopes("public_repo"), ["no write"; 4]);
    assert_eq!(with_scopes(""), ["no write"; 4]);
}

#[test]
fn a_token_that_cannot_be_used_is_refused_with_its_reason() {
    use GitHubTokenCheckFailure as Failure;
    for (path, status, expected) in [
        ("/user", 401, Failure::Rejected),
        ("/user", 403, Failure::Refused),
        ("/user", 500, Failure::Unexpected),
        ("/user", 429, Failure::RateLimited),
        ("/repos/acme/widgets", 404, Failure::RepositoryNotVisible),
        ("/repos/acme/widgets", 301, Failure::RepositoryMoved),
        ("/repos/acme/widgets", 403, Failure::Refused),
        (
            "/repos/acme/widgets/pulls?state=all&per_page=1",
            401,
            Failure::Rejected,
        ),
    ] {
        let (_, app) =
            github(move |request| (request.path == path).then(|| answer(status, json!({}))));
        assert_eq!(check(&app).unwrap_err(), expected, "{path} {status}");
        assert!(app.stored_token_statuses().is_empty());
    }
    let (_, app) = github(|_| Some(Err(GitHubAppApiFailure::Offline)));
    assert_eq!(check(&app).unwrap_err(), Failure::Unreachable);
    let (_, app) = github(|request| {
        (request.path == "/user").then(|| {
            let mut user = answer_to_ada(request)?;
            user.token_expiration = Some("2026-12-22 14:00:00 +0200".into());
            Ok(user)
        })
    });
    assert_eq!(check(&app).unwrap_err(), Failure::Expired);

    let (api, app) = github(|_| None);
    for malformed in ["", "two words", "line\nbreak", &"x".repeat(513)] {
        assert_eq!(
            app.check_token("acme", None, malformed.as_bytes().to_vec(), TIMEOUT)
                .unwrap_err(),
            Failure::Malformed
        );
    }
    assert!(api.seen().is_empty());
    assert_eq!(
        app.check_token("nobody", None, b"invented".to_vec(), TIMEOUT)
            .unwrap_err(),
        Failure::OwnerNotFound
    );
}

#[test]
fn a_stored_token_is_checked_again_and_keeps_when_it_was_added() {
    let (api, app) = github(|_| None);
    assert_eq!(
        app.check_stored_token("acme", None, TIMEOUT)
            .unwrap()
            .map(|_| ()),
        None
    );
    app.use_stored_token(check(&app).unwrap());
    api.advance(1_000);
    let again = app
        .check_stored_token("ACME", None, TIMEOUT)
        .unwrap()
        .unwrap();
    assert_eq!(again.account().added_at_epoch_ms, TEST_NOW_EPOCH_MS);
    assert_eq!(again.checked_repository(), Some("acme/widgets"));
}

#[test]
fn a_push_that_only_the_accounts_own_rights_would_allow_is_found_out() {
    let protection = |protected: bool, rules: serde_json::Value, exists: bool| {
        let (api, app) = github(move |request| {
            if request.path == "/repos/acme/widgets/branches/feature%2F7" {
                Some(answer(200, json!({ "protected": protected })))
            } else if request.path == "/repos/acme/widgets/rules/branches/feature%2F7?per_page=100"
            {
                Some(answer(200, rules.clone()))
            } else {
                None
            }
        });
        app.use_stored_token(check(&app).unwrap());
        let found = app
            .push_would_bypass_protection(&widgets(), "feature/7", exists, TIMEOUT)
            .unwrap();
        let _ = api;
        found
    };
    assert!(!protection(false, json!([]), true));
    assert!(protection(true, json!([]), true));
    assert!(protection(false, json!([{ "type": "pull_request" }]), true));
    let harmless = json!([{ "type": "non_fast_forward" }, { "type": "creation" }]);
    assert!(!protection(false, harmless.clone(), true));
    assert!(protection(false, harmless, false));

    // GitHub that does not say so is not a yes to pushing.
    let (_, app) = github(|request| {
        request
            .path
            .contains("/branches/")
            .then(|| answer(500, json!({})))
    });
    app.use_stored_token(check(&app).unwrap());
    assert!(
        app.push_would_bypass_protection(&widgets(), "feature/7", true, TIMEOUT)
            .is_err()
    );
    // Nobody's token: the App and the rules of GitHub itself are enough.
    app.forget_stored_token("acme");
    assert_eq!(
        app.push_would_bypass_protection(&widgets(), "feature/7", true, TIMEOUT),
        Ok(false)
    );
    assert_eq!(
        app.contents_access(&widgets(), TIMEOUT),
        Ok(GitHubAppContentsAccess::NoApp)
    );
}
