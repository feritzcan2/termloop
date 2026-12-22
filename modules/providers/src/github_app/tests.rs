use std::sync::atomic::{AtomicU16, Ordering};

use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::test_support::{
    FakeGitHubAppApi, TEST_APP_ID, TEST_NOW_EPOCH_MS, answer, test_app_key, test_app_registration,
};
use super::*;
use crate::pull_request_verdicts::{CommitStatusState, CommitStatusWrite};

const TIMEOUT: Duration = Duration::from_secs(5);
const OID: &str = "0123456789abcdef0123456789abcdef01234567";

fn repository(slug: &str) -> GitHubRepository {
    GitHubRepository::from_slug(slug).unwrap()
}

/// A client that would fail to start `gh`: its process registry cannot exist.
fn client(api: Arc<FakeGitHubAppApi>) -> GitHubClient {
    let app = GitHubAppConnection::with_api(api);
    app.connect(&test_app_registration(TEST_APP_ID)).unwrap();
    GitHubClient::new("/dev/null/no-such-registry").with_app(app)
}

fn status() -> CommitStatusWrite {
    CommitStatusWrite {
        context: "termloop/review".into(),
        state: CommitStatusState::Success,
        description: "Passed".into(),
    }
}

#[test]
fn the_jwt_is_short_lived_and_verifies_with_the_public_half() {
    for pem in [&test_app_key().pem, &test_app_key().pkcs8_pem] {
        let signer = AppSigner::from_pem(pem.as_bytes()).unwrap();
        let jwt = signer.jwt(TEST_APP_ID, TEST_NOW_EPOCH_MS).unwrap();
        let jwt = std::str::from_utf8(jwt.expose()).unwrap();
        let (signed, signature) = jwt.rsplit_once('.').unwrap();
        let signature = URL_SAFE_NO_PAD.decode(signature).unwrap();
        let public =
            UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &test_app_key().public_key);
        public.verify(signed.as_bytes(), &signature).unwrap();
        assert!(public.verify(b"other", &signature).is_err());

        let (header, claims) = signed.split_once('.').unwrap();
        let decode = |part: &str| -> Value {
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap()
        };
        assert_eq!(decode(header), json!({ "alg": "RS256", "typ": "JWT" }));
        let now = TEST_NOW_EPOCH_MS / 1_000;
        assert_eq!(
            decode(claims),
            json!({ "iat": now - 60, "exp": now + 540, "iss": "4242" })
        );
    }
    for bad in [
        "",
        "not a key",
        "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----",
        "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----",
    ] {
        assert!(AppSigner::from_pem(bad.as_bytes()).is_none(), "{bad:?}");
    }
}

#[test]
fn a_token_is_restricted_to_one_repository_and_what_the_call_needs() {
    let api = FakeGitHubAppApi::installed_on_acme();
    let client = client(api.clone());
    let widgets = repository("acme/widgets");
    for access in [
        AppAccess::CommitStatusWrite,
        AppAccess::CommentWrite,
        AppAccess::PullRequestList,
        AppAccess::PullRequestRead,
        AppAccess::CommitCompare,
        AppAccess::CommitChecksRead,
        AppAccess::JobLogRead,
    ] {
        client.acting_on(&widgets, access, TIMEOUT).unwrap();
    }
    let seen = api.seen();
    assert_eq!(seen[0].path, "/repos/acme/widgets/installation");
    assert!(seen.iter().all(|request| request.bearer.is_some()));
    let bodies = seen[1..]
        .iter()
        .map(|request| {
            assert_eq!(request.method, GitHubAppApiMethod::Post);
            assert_eq!(request.path, "/app/installations/77/access_tokens");
            request.body.clone()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        bodies,
        [
            json!({ "repositories": ["widgets"], "permissions": { "statuses": "write" } }),
            json!({ "repositories": ["widgets"], "permissions": { "pull_requests": "write" } }),
            json!({ "repositories": ["widgets"], "permissions": { "pull_requests": "read", "contents": "read", "checks": "read", "statuses": "read", "metadata": "read" } }),
            json!({ "repositories": ["widgets"], "permissions": { "pull_requests": "read", "contents": "read", "metadata": "read" } }),
            json!({ "repositories": ["widgets"], "permissions": { "contents": "read", "metadata": "read" } }),
            json!({ "repositories": ["widgets"], "permissions": { "checks": "read", "statuses": "read", "actions": "read", "contents": "read", "metadata": "read" } }),
            json!({ "repositories": ["widgets"], "permissions": { "actions": "read", "metadata": "read" } }),
        ]
    );
}

#[test]
fn a_token_is_reused_until_shortly_before_it_expires() {
    let api = FakeGitHubAppApi::installed_on_acme();
    let client = client(api.clone());
    let minted = || {
        api.seen()
            .iter()
            .filter(|request| request.method == GitHubAppApiMethod::Post)
            .count()
    };
    let act = |slug: &str| {
        client
            .acting_on(&repository(slug), AppAccess::PullRequestRead, TIMEOUT)
            .unwrap()
            .0
    };
    let acting = act("acme/widgets");
    assert_eq!(
        acting.repository_token.unwrap().secret().expose(),
        b"ghs_test-token"
    );
    act("ACME/Widgets");
    assert_eq!(minted(), 1, "names compare as GitHub compares them");
    act("acme/other");
    assert_eq!(minted(), 2, "another repository gets its own token");
    api.advance(54 * 60_000);
    act("acme/widgets");
    assert_eq!(minted(), 2);
    api.advance(60_000);
    act("acme/widgets");
    assert_eq!(minted(), 3, "the last five minutes are not used");

    // A token GitHub stopped accepting is dropped with its installation.
    let acting = act("acme/other");
    let before = api.seen().len();
    acting.repository_token.unwrap().forget();
    act("acme/other");
    assert_eq!(api.seen().len(), before + 2);
}

#[test]
fn without_an_app_or_an_installation_the_personal_login_acts_as_before() {
    let plain = GitHubClient::new("/dev/null/no-such-registry");
    let widgets = repository("acme/widgets");
    assert_eq!(plain.write_actor(&widgets), Ok(GitHubActor::Personal));
    let (acting, left) = plain
        .acting_on(&widgets, AppAccess::PullRequestRead, TIMEOUT)
        .unwrap();
    assert!(acting.repository_token.is_none());
    assert_eq!(left, TIMEOUT);

    let api = FakeGitHubAppApi::installed_on_acme();
    let client = client(api.clone());
    let foreign = repository("elsewhere/widgets");
    assert_eq!(client.write_actor(&foreign), Ok(GitHubActor::Personal));
    assert_eq!(
        client.write_actor(&widgets),
        Ok(GitHubActor::App(TEST_APP_ID))
    );
    let (acting, _) = client
        .acting_on(&foreign, AppAccess::PullRequestRead, TIMEOUT)
        .unwrap();
    assert!(acting.repository_token.is_none());
    assert!(Arc::ptr_eq(&acting.suppression, &client.suppression));
    // The App's rate-limit pauses are its own.
    let (acting, _) = client
        .acting_on(&widgets, AppAccess::PullRequestRead, TIMEOUT)
        .unwrap();
    assert!(!Arc::ptr_eq(&acting.suppression, &client.suppression));

    // "Not installed" is asked again soon.
    let before = api.seen().len();
    client.write_actor(&foreign).unwrap();
    assert_eq!(api.seen().len(), before);
    api.advance(INSTALLATION_ABSENT_TTL_MS);
    client.write_actor(&foreign).unwrap();
    assert_eq!(api.seen().len(), before + 1);

    client.app().disconnect();
    assert_eq!(client.write_actor(&widgets), Ok(GitHubActor::Personal));
}

#[test]
fn an_app_failure_never_becomes_the_personal_login() {
    let widgets = repository("acme/widgets");
    for (status, body, expected) in [
        (
            401,
            json!({ "message": "bad" }),
            GitHubAppFailure::Unauthorized,
        ),
        // What GitHub answers for an App it no longer has.
        (
            404,
            json!({ "message": "Integration not found" }),
            GitHubAppFailure::Unauthorized,
        ),
        (404, json!([]), GitHubAppFailure::Unauthorized),
        (403, json!({}), GitHubAppFailure::Refused),
        (301, json!({}), GitHubAppFailure::Failed),
        (500, json!({}), GitHubAppFailure::Failed),
        (429, json!({}), GitHubAppFailure::RateLimited),
        (200, json!({ "id": "x" }), GitHubAppFailure::Malformed),
    ] {
        let client = client(FakeGitHubAppApi::new(move |_| answer(status, body.clone())));
        assert_eq!(
            client.write_actor(&widgets),
            Err(expected.into()),
            "{status}"
        );
        assert_eq!(
            client
                .acting_on(&widgets, AppAccess::PullRequestRead, TIMEOUT)
                .map(|_| ()),
            Err(expected.into())
        );
    }
    let offline = client(FakeGitHubAppApi::new(|_| Err(GitHubAppApiFailure::Offline)));
    assert_eq!(
        offline.write_actor(&widgets),
        Err(GitHubWriteFailure::Provider(ProviderFailure::Offline))
    );

    let unusable = GitHubClient::new("/dev/null/no-such-registry");
    unusable.app().mark_unusable();
    assert_eq!(
        unusable.write_actor(&widgets),
        Err(GitHubWriteFailure::Provider(ProviderFailure::Unauthorized))
    );
}

#[test]
fn a_write_decided_to_be_the_apps_fails_when_the_app_cannot_make_it() {
    let widgets = repository("acme/widgets");
    let mint_status = Arc::new(AtomicU16::new(403));
    let refusing = mint_status.clone();
    let client = client(FakeGitHubAppApi::new(move |request| {
        if request.method == GitHubAppApiMethod::Get {
            answer(200, json!({ "id": 77, "suspended_at": null }))
        } else {
            answer(refusing.load(Ordering::Relaxed), json!({}))
        }
    }));
    let actor = client.write_actor(&widgets).unwrap();
    assert_eq!(actor, GitHubActor::App(TEST_APP_ID));
    // The token request failed, so nothing was sent as anyone: with the
    // personal login this client could only answer "gh unavailable".
    assert_eq!(
        client.set_commit_status(actor, &widgets, OID, &status()),
        Err(GitHubWriteFailure::PermissionDenied)
    );
    mint_status.store(401, Ordering::Relaxed);
    assert_eq!(
        client.create_pull_request_comment(actor, &widgets, 7, "body"),
        Err(GitHubWriteFailure::Provider(ProviderFailure::Unauthorized))
    );
    // Another App, or none any more, is not this actor either.
    assert_eq!(
        client.update_pull_request_comment(GitHubActor::App(1), &widgets, 9, "body"),
        Err(GitHubWriteFailure::Provider(ProviderFailure::Unauthorized))
    );
    client.app().disconnect();
    assert_eq!(
        client.set_commit_status(actor, &widgets, OID, &status()),
        Err(GitHubWriteFailure::PermissionDenied)
    );
}

#[test]
fn a_suspended_installation_stays_the_apps_and_fails() {
    let widgets = repository("acme/widgets");
    let client = client(FakeGitHubAppApi::new(|_| {
        answer(
            200,
            json!({ "id": 77, "suspended_at": "2026-12-01T00:00:00Z" }),
        )
    }));
    assert_eq!(
        client.app().installation_state(&widgets, TIMEOUT),
        Ok(GitHubAppInstallation::Suspended)
    );
    let actor = client.write_actor(&widgets).unwrap();
    assert_eq!(
        client.set_commit_status(actor, &widgets, OID, &status()),
        Err(GitHubWriteFailure::PermissionDenied)
    );
}

#[test]
fn a_rate_limited_app_is_paused_as_a_whole() {
    let api = FakeGitHubAppApi::new(|_| answer(429, json!({})));
    let client = client(api.clone());
    for slug in ["acme/one", "acme/two"] {
        assert_eq!(
            client.write_actor(&repository(slug)),
            Err(GitHubWriteFailure::Provider(ProviderFailure::RateLimited))
        );
    }
    assert_eq!(api.seen().len(), 1);
    api.advance(RATE_LIMIT_PAUSE_MS);
    client.write_actor(&repository("acme/one")).unwrap_err();
    assert_eq!(api.seen().len(), 2);
}

#[test]
fn the_private_document_round_trips_and_nothing_printed_holds_a_secret() {
    let registration = test_app_registration(TEST_APP_ID);
    let document = registration.to_private_document().unwrap();
    let restored = GitHubAppRegistration::from_private_document(&document).unwrap();
    assert_eq!(restored.identity(), registration.identity());
    assert_eq!(restored.to_private_document().unwrap(), document);
    assert!(GitHubAppRegistration::from_private_document(b"{}").is_none());

    let client = client(FakeGitHubAppApi::installed_on_acme());
    let (acting, _) = client
        .acting_on(
            &repository("acme/widgets"),
            AppAccess::PullRequestRead,
            TIMEOUT,
        )
        .unwrap();
    let request = GitHubAppApiRequest {
        method: GitHubAppApiMethod::Post,
        path: "/app-manifests/one-time-code/conversions".into(),
        bearer: SecureSecret::new(b"bearer-value".to_vec()),
        body: Some(b"body-value".to_vec()),
    };
    let printed = format!(
        "{registration:?} {client:?} {acting:?} {:?} {request:?}",
        client.app()
    );
    for secret in [
        "PRIVATE KEY",
        "webhook-secret-value",
        "ghs_test-token",
        "one-time-code",
        "bearer-value",
        "body-value",
    ] {
        assert!(!printed.contains(secret), "{secret}");
    }
}

#[test]
fn only_well_formed_facts_become_a_registration() {
    let good = test_app_registration(TEST_APP_ID).identity().clone();
    let key = || SecureSecret::new(test_app_key().pem.clone().into_bytes()).unwrap();
    assert!(GitHubAppRegistration::new(good.clone(), key(), None).is_some());
    let bad = |change: &dyn Fn(&mut GitHubAppIdentity)| {
        let mut identity = good.clone();
        change(&mut identity);
        GitHubAppRegistration::new(identity, key(), None).is_none()
    };
    assert!(bad(&|app| app.app_id = 0));
    assert!(bad(&|app| app.slug = "../evil".into()));
    assert!(bad(&|app| app.name = "a\nb".into()));
    assert!(bad(&|app| app.owner_login = "a/b".into()));
    assert!(bad(
        &|app| app.html_url = "https://github.com.evil.example/apps/x".into()
    ));
    assert!(bad(&|app| app.html_url = "javascript:alert(1)".into()));
    let no_key = SecureSecret::new(b"nope".to_vec()).unwrap();
    assert!(GitHubAppRegistration::new(good, no_key, None).is_none());
}
