use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;

use super::super::test_support::{
    FakeGitHubAppApi, TEST_ACCESS_TOKEN, TEST_APP_ID, TEST_NOW_EPOCH_MS, answer, answer_to_ada,
    test_app_registration,
};
use super::super::{
    AppAccess, GitHubActor, GitHubAppBotAuthor, GitHubAppContentsAccess, NewPullRequest,
};
use super::*;
use crate::pull_request_verdicts::{CommitStatusState, CommitStatusWrite};
use crate::{GitHubClient, GitHubWriteFailure, ProviderFailure};

const TIMEOUT: Duration = Duration::from_secs(5);
const OID: &str = "0123456789abcdef0123456789abcdef01234567";
const ADA: GitHubActor = GitHubActor::Token(501);

fn repository(slug: &str) -> GitHubRepository {
    GitHubRepository::from_slug(slug).unwrap()
}

fn token(owner: &str, expires_at_epoch_ms: Option<u64>) -> GitHubStoredToken {
    GitHubStoredToken::new(
        GitHubTokenAccount {
            owner: owner.into(),
            login: "ada".into(),
            id: 501,
            kind: GitHubTokenKind::FineGrained,
            added_at_epoch_ms: TEST_NOW_EPOCH_MS,
            expires_at_epoch_ms,
        },
        Arc::new(SecureSecret::new(TEST_ACCESS_TOKEN.as_bytes().to_vec()).unwrap()),
        None,
    )
    .unwrap()
}

/// A client that would fail to start `gh`, with a token for `acme`.
fn client(api: Arc<FakeGitHubAppApi>) -> GitHubClient {
    let app = GitHubAppConnection::with_api(api);
    app.use_stored_token(token("Acme", None));
    GitHubClient::new("/dev/null/no-such-registry").with_app(app)
}

fn status() -> CommitStatusWrite {
    CommitStatusWrite {
        context: "termloop/review".into(),
        state: CommitStatusState::Success,
        description: "Passed".into(),
    }
}

fn rejected() -> GitHubWriteFailure {
    GitHubWriteFailure::Provider(ProviderFailure::Unauthorized)
}

#[test]
fn the_app_then_the_owners_token_then_the_personal_login_acts() {
    // The App is installed on `acme` alone; tokens exist for two owners.
    let client = client(FakeGitHubAppApi::installed_on_acme());
    let app = client.app();
    app.use_stored_token(token("umbrella", None));
    let widgets = repository("acme/widgets");
    let other = repository("Umbrella/tools");
    let nobodys = repository("elsewhere/tools");
    assert_eq!(client.write_actor(&widgets), Ok(ADA));
    app.connect(&test_app_registration(TEST_APP_ID)).unwrap();
    assert_eq!(
        client.write_actor(&widgets),
        Ok(GitHubActor::App(TEST_APP_ID))
    );
    assert_eq!(client.write_actor(&other), Ok(ADA));
    assert_eq!(client.write_actor(&nobodys), Ok(GitHubActor::Personal));
    // Only where nobody else acts is the server's own login the reader.
    for (repository, own_login) in [(&widgets, false), (&other, false), (&nobodys, true)] {
        assert_eq!(client.reads_with_own_login(repository, TIMEOUT), own_login);
    }
    let plain = GitHubClient::new("/dev/null/no-such-registry");
    assert!(plain.reads_with_own_login(&widgets, TIMEOUT));

    let holds = |slug: &str| {
        client
            .acting_on(&repository(slug), AppAccess::PullRequestRead, TIMEOUT)
            .unwrap()
            .0
            .repository_token
            .map(|token| token.secret().expose().to_vec())
    };
    assert_eq!(holds("acme/widgets").unwrap(), b"ghs_test-token");
    assert_eq!(
        holds("umbrella/tools").unwrap(),
        TEST_ACCESS_TOKEN.as_bytes()
    );
    assert_eq!(holds("elsewhere/tools"), None);
}

#[test]
fn an_app_that_cannot_answer_is_not_replaced_by_the_token() {
    let client = client(FakeGitHubAppApi::new(|_| answer(500, json!({}))));
    client
        .app()
        .connect(&test_app_registration(TEST_APP_ID))
        .unwrap();
    client.write_actor(&repository("acme/widgets")).unwrap_err();
    client.app().mark_unusable();
    assert_eq!(
        client.write_actor(&repository("acme/widgets")),
        Err(rejected())
    );
}

#[test]
fn a_rejected_token_fails_and_nobody_else_acts() {
    let api = FakeGitHubAppApi::new(answer_to_ada);
    let client = client(api.clone());
    let widgets = repository("acme/widgets");
    let (acting, _) = client
        .acting_on(&widgets, AppAccess::CommentWrite, TIMEOUT)
        .unwrap();
    // What `gh` does on a 401.
    acting.repository_token.unwrap().forget();
    assert_eq!(client.write_actor(&widgets), Ok(ADA));
    // With the personal login this client could only say "gh unavailable".
    assert_eq!(
        client.set_commit_status(ADA, &widgets, OID, &status()),
        Err(rejected())
    );
    assert_eq!(
        client.list_repository_pull_requests(
            &widgets,
            crate::RepositoryPullRequestFilter::All,
            TIMEOUT
        ),
        Err(ProviderFailure::Unauthorized)
    );
    for failure in [
        client.app().push_authorization(&widgets, TIMEOUT).err(),
        client.app().fetch_authorization(&widgets, TIMEOUT).err(),
        client.app().contents_access(&widgets, TIMEOUT).err(),
        client.app().may_open_pull_requests(&widgets, TIMEOUT).err(),
    ] {
        assert_eq!(failure, Some(GitHubAppFailure::TokenRejected));
    }
    assert_eq!(
        client.app().stored_token_statuses()[0].state,
        GitHubTokenState::Rejected
    );
    // It is tried again after a while, by itself.
    api.advance(REJECTED_PAUSE_MS);
    assert!(client.app().push_authorization(&widgets, TIMEOUT).is_ok());
}

#[test]
fn an_expired_token_and_an_unreadable_file_fail_the_same_way() {
    let api = FakeGitHubAppApi::new(answer_to_ada);
    let client = client(api.clone());
    let widgets = repository("acme/widgets");
    client
        .app()
        .use_stored_token(token("acme", Some(TEST_NOW_EPOCH_MS + 1_000)));
    assert!(client.app().fetch_authorization(&widgets, TIMEOUT).is_ok());
    api.advance(1_000);
    assert_eq!(
        client.app().fetch_authorization(&widgets, TIMEOUT).err(),
        Some(GitHubAppFailure::TokenRejected)
    );
    assert_eq!(
        client.app().stored_token_statuses()[0].state,
        GitHubTokenState::Expired
    );

    client.app().mark_stored_tokens_unreadable();
    assert_eq!(client.write_actor(&widgets), Err(rejected()));
    assert_eq!(
        client.write_actor(&repository("elsewhere/tools")),
        Err(rejected()),
        "nobody knows whether a token was stored for this owner"
    );
}

#[test]
fn a_removed_or_replaced_token_is_not_the_identity_a_write_was_decided_for() {
    let client = client(FakeGitHubAppApi::new(answer_to_ada));
    let widgets = repository("acme/widgets");
    assert!(client.app().forget_stored_token("ACME"));
    assert!(!client.app().forget_stored_token("acme"));
    assert_eq!(
        client.set_commit_status(ADA, &widgets, OID, &status()),
        Err(GitHubWriteFailure::PermissionDenied)
    );
    assert_eq!(client.write_actor(&widgets), Ok(GitHubActor::Personal));
    let mut account = token("acme", None).account;
    account.id = 777;
    let secret = SecureSecret::new(b"invented-other".to_vec()).unwrap();
    client
        .app()
        .use_stored_token(GitHubStoredToken::new(account, Arc::new(secret), None).unwrap());
    assert_eq!(
        client.set_commit_status(ADA, &widgets, OID, &status()),
        Err(GitHubWriteFailure::PermissionDenied)
    );
}

#[test]
fn a_token_pushes_commits_as_an_agent_and_not_as_its_person() {
    let client = client(FakeGitHubAppApi::new(answer_to_ada));
    let app = client.app();
    let widgets = repository("acme/widgets");
    assert_eq!(
        app.contents_access(&widgets, TIMEOUT),
        Ok(GitHubAppContentsAccess::Write)
    );
    assert_eq!(
        app.bot_author(&widgets, TIMEOUT),
        Ok(GitHubAppBotAuthor {
            name: "TermLoop agent".into(),
            email: "agent@termloop.invalid".into(),
        })
    );
    let expected = format!(
        "basic {}",
        STANDARD.encode(format!("x-access-token:{TEST_ACCESS_TOKEN}"))
    );
    for authorization in [
        app.push_authorization(&widgets, TIMEOUT).unwrap(),
        app.fetch_authorization(&widgets, TIMEOUT).unwrap().unwrap(),
    ] {
        assert_eq!(authorization.expose(), expected.as_bytes());
    }
    // Without a token there is no push, and Git's own helpers fetch.
    let nobodys = repository("elsewhere/tools");
    assert_eq!(
        app.push_authorization(&nobodys, TIMEOUT).err(),
        Some(GitHubAppFailure::Refused)
    );
    assert!(
        app.fetch_authorization(&nobodys, TIMEOUT)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_permission_github_refused_is_missing_until_it_works_again() {
    let code = Arc::new(AtomicU16::new(403));
    let answering = code.clone();
    let client = client(FakeGitHubAppApi::new(move |_| {
        let status = answering.load(Ordering::Relaxed);
        answer(
            status,
            if status == 403 {
                json!({ "message": "Resource not accessible by personal access token" })
            } else {
                let side = |branch: &str| json!({ "ref": branch, "sha": OID, "repo": { "full_name": "acme/widgets" } });
                json!({
                    "number": 7, "state": "open",
                    "head": side("termloop/1"), "base": side("main"),
                })
            },
        )
    }));
    let app = client.app();
    let widgets = repository("acme/widgets");
    let open = || {
        app.open_pull_request(
            &widgets,
            &NewPullRequest {
                title: "Fix".into(),
                body: "Body".into(),
                head_branch: "termloop/1".into(),
                base_branch: "main".into(),
            },
            TIMEOUT,
        )
    };
    assert_eq!(app.may_open_pull_requests(&widgets, TIMEOUT), Ok(true));
    assert_eq!(open().err(), Some(GitHubAppFailure::TokenRefused));
    assert_eq!(
        app.may_open_pull_requests(&widgets, TIMEOUT),
        Err(GitHubAppFailure::TokenRefused)
    );
    // Other permissions and other repositories are not concerned.
    assert!(app.contents_access(&widgets, TIMEOUT).is_ok());
    assert_eq!(
        app.may_open_pull_requests(&repository("acme/other"), TIMEOUT),
        Ok(true)
    );
    code.store(201, Ordering::Relaxed);
    assert_eq!(open().unwrap().number, 7);
    assert_eq!(app.may_open_pull_requests(&widgets, TIMEOUT), Ok(true));

    // A refused push says what is missing as well.
    assert!(app.note_refused_push(&widgets, GitHubTokenPermission::Contents));
    assert_eq!(
        app.contents_access(&widgets, TIMEOUT),
        Err(GitHubAppFailure::TokenRefused)
    );
    assert!(!app.note_refused_push(
        &repository("elsewhere/tools"),
        GitHubTokenPermission::Contents
    ));
}

#[test]
fn the_private_document_round_trips_and_nothing_printed_holds_the_token() {
    let checks = vec![GitHubTokenPermissionCheck {
        permission: GitHubTokenPermission::Contents,
        access: GitHubPermissionAccess::Write,
        state: GitHubPermissionState::Missing,
    }];
    let mut stored = token("acme", Some(TEST_NOW_EPOCH_MS));
    stored.checked = Some(("acme/widgets".into(), checks));
    let document =
        stored_tokens_to_private_document(&[stored.clone(), token("umbrella", None)]).unwrap();
    let restored = stored_tokens_from_private_document(&document).unwrap();
    assert_eq!(
        stored_tokens_to_private_document(&restored).unwrap(),
        document
    );
    assert_eq!(restored[0].account(), stored.account());
    for broken in [
        &b"{}"[..],
        br#"{"version":2,"tokens":[]}"#,
        br#"{"version":1,"tokens":[{"owner":"acme"}]}"#,
    ] {
        assert!(stored_tokens_from_private_document(broken).is_none());
    }

    let client = client(FakeGitHubAppApi::new(answer_to_ada));
    client.app().use_stored_tokens(restored.clone());
    let (acting, _) = client
        .acting_on(
            &repository("umbrella/tools"),
            AppAccess::CommentWrite,
            TIMEOUT,
        )
        .unwrap();
    let printed = format!(
        "{restored:?} {client:?} {acting:?} {:?} {:?}",
        client.app(),
        client.app().stored_token_statuses()
    );
    assert!(printed.contains("umbrella"));
    assert!(!printed.contains("invented"), "{printed}");
}

/// What recognising a change's later pull request reads.
#[test]
fn a_changes_pull_requests_are_read_as_the_app_then_the_token_then_the_login() {
    let widgets = repository("acme/widgets");
    let read = |client: &GitHubClient| {
        [
            client
                .change_pull_request_facts(&widgets, &[7, 8], TIMEOUT)
                .map(|_| ()),
            client
                .change_diff(&widgets, &crate::ChangeDiffOf::PullRequest(8), TIMEOUT)
                .map(|_| ()),
            client
                .change_diff(&widgets, &crate::ChangeDiffOf::Commit(OID.into()), TIMEOUT)
                .map(|_| ()),
        ]
    };
    // Nobody else: the personal login's `gh`, which cannot start here.
    let personal = GitHubClient::new("/dev/null/no-such-registry");
    let unavailable = read(&personal);
    assert!(unavailable.iter().all(Result::is_err));
    assert!(!unavailable.contains(&Err(ProviderFailure::Unauthorized)));

    // A rejected token ends the read; the personal login never takes over.
    let stored = client(FakeGitHubAppApi::new(answer_to_ada));
    assert_eq!(read(&stored), unavailable, "an accepted token goes to `gh`");
    stored.app().mark_stored_tokens_unreadable();
    assert_eq!(read(&stored), [Err(ProviderFailure::Unauthorized); 3]);

    // The App before the token, with what a commit's diff needs.
    let api = FakeGitHubAppApi::installed_on_acme();
    let app = client(api.clone());
    app.app()
        .connect(&test_app_registration(TEST_APP_ID))
        .unwrap();
    assert_eq!(read(&app), unavailable);
    let minted = api.seen().pop().unwrap();
    assert_eq!(
        minted.body,
        json!({
            "repositories": ["widgets"],
            "permissions": { "pull_requests": "read", "contents": "read", "metadata": "read" },
        })
    );
}
