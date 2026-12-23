use std::sync::atomic::{AtomicU16, Ordering};

use termloop_providers::github_app_test_support::{
    TEST_ACCESS_TOKEN, TEST_NOW_EPOCH_MS, answer, answer_to_ada,
};
use termloop_providers::{GitHubActor, GitHubAppFailure, GitHubWriteFailure, ProviderFailure};

use super::super::tests::{Root, github_checkout, runtime_with};
use super::*;

fn github() -> std::sync::Arc<termloop_providers::github_app_test_support::FakeGitHubAppApi> {
    termloop_providers::github_app_test_support::FakeGitHubAppApi::new(answer_to_ada)
}

fn add(core: &CoreRuntime, repository: &str) -> Result<Value, CoreError> {
    core.plan_github_token_addition(json!({
        "repository": repository,
        "token": format!(" {TEST_ACCESS_TOKEN}\n"),
    }))?
    .execute()
}

fn refusal(result: Result<Value, CoreError>) -> GitHubTokenRefusal {
    match result {
        Err(CoreError::GitHubTokenRefused(refusal)) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn widgets() -> GitHubRepository {
    GitHubRepository::from_slug("acme/widgets").unwrap()
}

fn actor(core: &CoreRuntime) -> Result<GitHubActor, GitHubWriteFailure> {
    core.github_client.as_ref().unwrap().write_actor(&widgets())
}

fn file(root: &Root) -> PathBuf {
    root.0
        .join(GITHUB_TOKENS_DIRECTORY)
        .join(GITHUB_TOKENS_FILE)
}

#[test]
fn a_token_is_stored_privately_used_after_a_restart_and_removed() {
    let root = Root::new("github-token-store");
    let mut core = runtime_with(&root.0, github());
    core.configure_github_tokens(&root.0).unwrap();
    let added = add(&core, "https://github.com/acme/widgets").unwrap();
    assert_eq!(added["token"]["owner"], "acme");
    assert_eq!(added["token"]["accountLogin"], "ada");
    assert_eq!(added["token"]["kind"], "fineGrained");
    assert_eq!(added["token"]["state"], "accepted");
    assert_eq!(added["token"]["addedAtEpochMs"], TEST_NOW_EPOCH_MS);
    assert_eq!(
        added["token"]["repositories"][0]["permissions"][1],
        json!({ "permission": "contents", "access": "write", "state": "unknown" })
    );
    assert_eq!(actor(&core), Ok(GitHubActor::Token(501)));

    let stored = std::fs::read_to_string(file(&root)).unwrap();
    assert!(stored.contains(TEST_ACCESS_TOKEN));
    // Only the daemon's own OS user may read it.
    termloop_platform::test_support::assert_private_file(&file(&root));
    let status = core.plan_github_app_status().observe();
    assert_eq!(status["state"], "notConfigured");
    assert_eq!(status["tokens"][0], added["token"]);
    let state_document = std::fs::read_to_string(root.0.join("state.json")).unwrap_or_default();
    for shown in [
        added.to_string(),
        status.to_string(),
        state_document,
        format!("{:?}", core.github_client),
    ] {
        assert!(!shown.contains("invented"), "{shown}");
    }

    // A restart.
    let mut core = runtime_with(&root.0, github());
    core.configure_github_tokens(&root.0).unwrap();
    assert_eq!(actor(&core), Ok(GitHubActor::Token(501)));

    let remove = |owner: &str| {
        core.plan_github_token_removal(&json!({ "owner": owner }))
            .unwrap()
            .execute()
            .unwrap()
    };
    assert_eq!(remove("umbrella"), json!({ "removed": false }));
    assert_eq!(remove("Acme"), json!({ "removed": true }));
    assert!(!file(&root).exists());
    assert_eq!(actor(&core), Ok(GitHubActor::Personal));
    assert_eq!(
        core.plan_github_app_status().observe(),
        json!({ "state": "notConfigured", "projects": [] })
    );
}

#[test]
fn a_token_github_rejects_is_not_stored_and_its_refusal_never_names_it() {
    let root = Root::new("github-token-rejected");
    let api = termloop_providers::github_app_test_support::FakeGitHubAppApi::new(|_| {
        answer(401, json!({ "message": "Bad credentials" }))
    });
    let mut core = runtime_with(&root.0, api);
    core.configure_github_tokens(&root.0).unwrap();
    let error = add(&core, "acme/widgets").unwrap_err();
    assert!(!format!("{error} {error:?}").contains("invented"));
    assert_eq!(refusal(Err(error)), GitHubTokenRefusal::Rejected);
    assert!(!file(&root).exists());
    assert_eq!(actor(&core), Ok(GitHubActor::Personal));
    for params in [
        json!({ "repository": "acme/widgets" }),
        json!({ "repository": "https://elsewhere.example/a/b", "token": "invented" }),
        json!({ "repository": "acme/widgets", "token": { "invented": 1 } }),
    ] {
        let Err(error) = core.plan_github_token_addition(params) else {
            panic!("accepted");
        };
        assert!(matches!(error, CoreError::InvalidParams(_)));
        assert!(!error.to_string().contains("invented"));
    }
}

#[test]
fn a_replacement_that_fails_keeps_the_old_token() {
    let root = Root::new("github-token-replace");
    let user = std::sync::Arc::new(AtomicU16::new(200));
    let status = user.clone();
    let api = termloop_providers::github_app_test_support::FakeGitHubAppApi::new(move |request| {
        match status.load(Ordering::Relaxed) {
            200 => answer_to_ada(request),
            other => answer(other, json!({})),
        }
    });
    let mut core = runtime_with(&root.0, api);
    core.configure_github_tokens(&root.0).unwrap();
    add(&core, "acme/widgets").unwrap();
    user.store(401, Ordering::Relaxed);
    assert_eq!(
        refusal(add(&core, "acme/widgets")),
        GitHubTokenRefusal::Rejected
    );
    assert_eq!(actor(&core), Ok(GitHubActor::Token(501)));

    // Checking the stored one again shows what GitHub thinks of it now.
    let check = |params: Value| core.plan_github_token_recheck(&params).unwrap().execute();
    assert_eq!(
        refusal(check(json!({ "owner": "acme" }))),
        GitHubTokenRefusal::Rejected
    );
    let shown = core.plan_github_app_status().observe();
    assert_eq!(shown["tokens"][0]["state"], "rejected");
    let app = core.github_app_connection().unwrap();
    assert_eq!(
        app.fetch_authorization(&widgets(), CHECK_DEADLINE).err(),
        Some(GitHubAppFailure::TokenRejected)
    );
    user.store(200, Ordering::Relaxed);
    assert_eq!(
        check(json!({ "owner": "ACME" })).unwrap()["token"]["state"],
        "accepted"
    );
    assert!(app.fetch_authorization(&widgets(), CHECK_DEADLINE).is_ok());
    assert_eq!(
        refusal(check(json!({ "owner": "umbrella" }))),
        GitHubTokenRefusal::NotStored
    );
    assert!(
        core.plan_github_token_recheck(&json!({ "owner": "acme", "repository": "other/x" }))
            .is_err()
    );
}

#[test]
fn an_owner_alone_is_checked_against_one_of_its_projects() {
    let root = Root::new("github-token-owner");
    let mut core = runtime_with(&root.0, github());
    core.configure_github_tokens(&root.0).unwrap();
    let added = add(&core, "acme").unwrap();
    assert_eq!(added["token"]["repositories"], json!([]));
    for (name, slug) in [("other", "umbrella/x"), ("widgets", "Acme/widgets")] {
        let folder = root.0.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        github_checkout(&folder, slug);
        core.handle(
            "project.create",
            json!({ "name": name, "folderPath": folder.to_str().unwrap() }),
        )
        .unwrap();
    }
    // GitHub's fake knows the repository by its lower-case name alone.
    assert_eq!(
        refusal(add(&core, "acme")),
        GitHubTokenRefusal::RepositoryNotVisible
    );
    assert_eq!(actor(&core), Ok(GitHubActor::Token(501)));
}

#[test]
fn unreadable_tokens_fail_the_work_and_are_removed_together() {
    let root = Root::new("github-token-broken");
    std::fs::create_dir_all(root.0.join(GITHUB_TOKENS_DIRECTORY)).unwrap();
    std::fs::write(file(&root), b"{\"version\":9}").unwrap();
    let mut core = runtime_with(&root.0, github());
    assert_eq!(
        core.configure_github_tokens(&root.0),
        Err(GitHubTokenStoreError)
    );
    assert_eq!(
        actor(&core),
        Err(GitHubWriteFailure::Provider(ProviderFailure::Unauthorized))
    );
    assert_eq!(
        core.plan_github_app_status().observe(),
        json!({ "state": "notConfigured", "projects": [], "tokensUnreadable": true })
    );
    assert_eq!(
        refusal(add(&core, "acme/widgets")),
        GitHubTokenRefusal::StoredUnreadable
    );
    core.plan_github_token_removal(&json!({ "owner": "acme" }))
        .unwrap()
        .execute()
        .unwrap();
    assert!(!file(&root).exists());
    add(&core, "acme/widgets").unwrap();
}

#[test]
fn a_clone_or_fetch_reads_with_the_token_and_never_with_another_login() {
    let root = Root::new("github-token-clone");
    let mut core = runtime_with(&root.0, github());
    core.configure_github_tokens(&root.0).unwrap();
    let app = core.github_app_connection().unwrap();
    let read = |slug: &str| {
        super::super::git_access::read_credential(
            Some(&app),
            &GitHubRepository::from_slug(slug).unwrap(),
        )
        .map(|credential| credential.is_some())
    };
    assert_eq!(read("acme/widgets"), Ok(false));
    add(&core, "acme/widgets").unwrap();
    assert_eq!(read("acme/widgets"), Ok(true));
    assert_eq!(read("elsewhere/x"), Ok(false), "Git's own helpers");

    // Rejected: the clone ends before Git starts.
    let plan = core
        .plan_github_project_clone(json!({ "repository": "acme/widgets" }), &root.0)
        .unwrap();
    app.mark_stored_tokens_unreadable();
    let error = plan.execute().unwrap_err();
    assert!(
        matches!(
            &error,
            CoreError::ProjectCloneRefused(crate::project::ProjectCloneRefusal::TokenRejected {
                owner
            }) if owner == "acme"
        ),
        "{error:?}"
    );
}
