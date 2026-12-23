use std::sync::Arc;

use serde_json::{Value, json};
use termloop_providers::github_app_test_support::{
    FakeGitHubAppApi, TEST_APP_ID, answer, test_app_key, test_app_registration,
};
use termloop_providers::{
    GitHubActor, GitHubAppConnection, GitHubClient, GitHubRepository, GitHubWriteFailure,
};
use termloop_terminal::TerminalService;

use super::*;
use crate::CoreError;

pub(super) struct Root(pub(super) PathBuf);

impl Root {
    pub(super) fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("termloop-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn runtime(root: &Path) -> CoreRuntime {
    let mut runtime =
        CoreRuntime::open(root.join("state.json"), TerminalService::default(), 1).unwrap();
    runtime.github_client = Some(GitHubClient::new(root.join("processes")));
    runtime
}

#[test]
fn a_stored_app_is_used_again_after_a_restart_until_it_is_removed() {
    let root = Root::new("github-app-store");
    let store = GitHubAppStore::new(&root.0);
    assert!(store.load().unwrap().is_none());
    let mut core = runtime(&root.0);
    core.configure_github_app(&root.0).unwrap();
    assert!(
        core.github_client
            .as_ref()
            .unwrap()
            .app()
            .identity()
            .is_none()
    );

    store.save(&test_app_registration(TEST_APP_ID)).unwrap();
    core.configure_github_app(&root.0).unwrap();
    let app = core.github_client.as_ref().unwrap().app().clone();
    assert_eq!(app.identity().unwrap().app_id, TEST_APP_ID);
    // The state document knows nothing about it.
    let state = std::fs::read_to_string(root.0.join("state.json")).unwrap_or_default();
    assert!(!state.contains("PRIVATE KEY") && !state.contains("webhook-secret-value"));

    store.remove().unwrap();
    store.remove().unwrap();
    assert!(store.load().unwrap().is_none());
}

#[test]
fn an_unreadable_stored_app_is_an_error_never_the_personal_login() {
    let root = Root::new("github-app-broken");
    let store = GitHubAppStore::new(&root.0);
    store.save(&test_app_registration(TEST_APP_ID)).unwrap();
    std::fs::write(store.file(), b"{\"version\":1}").unwrap();
    let mut core = runtime(&root.0);
    assert_eq!(core.configure_github_app(&root.0), Err(GitHubAppStoreError));
    let github = core.github_client.as_ref().unwrap();
    assert!(github.app().is_unusable());
    let repository = GitHubRepository::from_slug("acme/widgets").unwrap();
    let actor = github.write_actor(&repository);
    assert!(matches!(actor, Err(GitHubWriteFailure::Provider(_))));
    assert_ne!(actor, Ok(GitHubActor::Personal));
}

const NOW: u64 = 1_000_000;

fn begin(core: &mut CoreRuntime, now: u64) -> Result<Value, CoreError> {
    core.begin_github_app(
        &json!({ "returnUrl": "https://teams.acme.example/", "organization": "acme" }),
        now,
    )
}

/// A runtime whose GitHub is `api`, ready to be given an App.
pub(super) fn runtime_with(root: &Path, api: Arc<FakeGitHubAppApi>) -> CoreRuntime {
    let mut core = runtime(root);
    core.github_client = core
        .github_client
        .take()
        .map(|github| github.with_app(GitHubAppConnection::with_api(api)));
    core.configure_github_app(root).unwrap();
    core
}

/// GitHub creating an App for any code, installed on `acme` alone.
fn creating_github() -> Arc<FakeGitHubAppApi> {
    FakeGitHubAppApi::new(|request| {
        if request.path.starts_with("/app-manifests/") {
            answer(
                201,
                json!({
                    "id": TEST_APP_ID, "slug": "termloop-teams-acme",
                    "name": "TermLoop Teams Acme", "owner": { "login": "acme" },
                    "html_url": "https://github.com/apps/termloop-teams-acme",
                    "client_id": "Iv23x", "client_secret": "client-secret-value",
                    "webhook_secret": "webhook-secret-value", "pem": test_app_key().pem,
                }),
            )
        } else if request.path.starts_with("/repos/acme/") {
            answer(200, json!({ "id": 77, "suspended_at": null }))
        } else {
            answer(404, json!({ "message": "Not Found" }))
        }
    })
}

fn complete(core: &mut CoreRuntime, state: &Value, now: u64) -> Result<Value, CoreError> {
    core.plan_github_app_completion(&json!({ "code": "one-time-code", "state": state }), now)?
        .execute()
}

fn refusal(result: Result<Value, CoreError>) -> GitHubAppRefusal {
    match result {
        Err(CoreError::GitHubAppRefused(refusal)) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_state_works_once_only_for_its_own_creation_and_expires() {
    let root = Root::new("github-app-state");
    let api = creating_github();
    let mut core = runtime_with(&root.0, api.clone());
    assert_eq!(
        refusal(complete(&mut core, &json!("never-begun"), NOW)),
        GitHubAppRefusal::StateInvalid
    );

    let first = begin(&mut core, NOW).unwrap();
    assert_eq!(first["expiresAtEpochMs"], NOW + GITHUB_APP_STATE_TTL_MS);
    let second = begin(&mut core, NOW).unwrap();
    assert_ne!(first["state"], second["state"]);
    assert!(second["state"].as_str().unwrap().len() >= 43, "256 bits");
    // A newer creation replaces the older one; a forgery ends neither.
    for wrong in [&first["state"], &json!("forged")] {
        assert_eq!(
            refusal(complete(&mut core, wrong, NOW)),
            GitHubAppRefusal::StateInvalid
        );
    }
    let expired = NOW + GITHUB_APP_STATE_TTL_MS;
    assert_eq!(
        refusal(complete(&mut core, &second["state"], expired)),
        GitHubAppRefusal::StateInvalid
    );
    assert!(api.seen().is_empty(), "no code was exchanged");

    let begun = begin(&mut core, NOW).unwrap();
    complete(&mut core, &begun["state"], NOW + 1).unwrap();
    assert_eq!(
        refusal(complete(&mut core, &begun["state"], NOW + 1)),
        GitHubAppRefusal::StateInvalid
    );
    assert_eq!(api.seen().len(), 1);
    assert_eq!(
        refusal(begin(&mut core, NOW)),
        GitHubAppRefusal::AlreadyConfigured
    );
}

#[test]
fn a_running_completion_blocks_another_creation_until_it_ends() {
    let root = Root::new("github-app-busy");
    let mut core = runtime_with(&root.0, creating_github());
    let begun = begin(&mut core, NOW).unwrap();
    let running = core
        .plan_github_app_completion(&json!({ "code": "c", "state": begun["state"] }), NOW)
        .unwrap();
    assert_eq!(refusal(begin(&mut core, NOW)), GitHubAppRefusal::Busy);
    drop(running);
    begin(&mut core, NOW).unwrap();
}

#[test]
fn a_failed_exchange_leaves_no_app_and_names_neither_code_nor_state() {
    let root = Root::new("github-app-refused");
    for (status, expected) in [
        (404, GitHubAppRefusal::CodeRefused),
        (500, GitHubAppRefusal::Unreachable),
        (201, GitHubAppRefusal::AnswerUnusable),
    ] {
        let api = FakeGitHubAppApi::new(move |_| answer(status, json!({ "message": "x" })));
        let mut core = runtime_with(&root.0, api);
        let begun = begin(&mut core, NOW).unwrap();
        let error = complete(&mut core, &begun["state"], NOW).unwrap_err();
        let printed = format!("{error} {error:?}");
        assert!(!printed.contains("one-time-code"));
        assert!(!printed.contains(begun["state"].as_str().unwrap()));
        assert_eq!(refusal(Err(error)), expected);
        assert!(GitHubAppStore::new(&root.0).load().unwrap().is_none());
        assert_eq!(
            core.plan_github_app_status().observe()["state"],
            "notConfigured"
        );
    }
}

#[test]
fn unusable_input_never_starts_a_creation() {
    let root = Root::new("github-app-input");
    let mut core = runtime_with(&root.0, creating_github());
    for params in [
        json!({}),
        json!({ "returnUrl": "http://teams.acme.example/" }),
        json!({ "returnUrl": "https://user@teams.acme.example/" }),
        json!({ "returnUrl": "https://a.example/", "organization": "a/b" }),
        json!({ "returnUrl": "https://a.example/", "name": "" }),
    ] {
        assert!(matches!(
            core.begin_github_app(&params, NOW),
            Err(CoreError::InvalidParams(_))
        ));
    }
}

pub(super) fn github_checkout(folder: &Path, slug: &str) {
    let git = folder.join(".git");
    std::fs::create_dir_all(git.join("objects")).unwrap();
    std::fs::create_dir_all(git.join("refs/heads")).unwrap();
    std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(
        git.join("config"),
        format!(
            "[core]\n\trepositoryformatversion = 0\n[remote \"origin\"]\n\turl = https://github.com/{slug}.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n"
        ),
    )
    .unwrap();
}

#[test]
fn status_shows_public_facts_and_every_following_project_and_no_secret() {
    let root = Root::new("github-app-status");
    let api = creating_github();
    let mut core = runtime_with(&root.0, api.clone());
    let revision = |core: &CoreRuntime| core.state_revision();
    for (name, slug) in [
        ("installed", Some("acme/widgets")),
        ("elsewhere", Some("other/widgets")),
        ("no-remote", None),
        ("not-following", Some("acme/quiet")),
    ] {
        let folder = root.0.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        if let Some(slug) = slug {
            github_checkout(&folder, slug);
        }
        let project = core
            .handle(
                "project.create",
                json!({ "name": name, "folderPath": folder.to_str().unwrap() }),
            )
            .unwrap();
        if name != "not-following" {
            let expected = revision(&core);
            core.create_pull_request_task_source(
                format!("source-{name}"),
                project["id"].as_str().unwrap(),
                "Pull requests".into(),
                vec!["main".into()],
                "review",
                5,
                300,
                expected,
                NOW,
                false,
                false,
            )
            .unwrap();
        }
    }
    assert_eq!(
        core.plan_github_app_status().observe(),
        json!({ "state": "notConfigured", "projects": [] })
    );

    let begun = begin(&mut core, NOW).unwrap();
    let completed = complete(&mut core, &begun["state"], NOW).unwrap();
    let status = core.plan_github_app_status().observe();
    assert_eq!(status["state"], "connected");
    assert_eq!(
        status["app"],
        json!({
            "name": "TermLoop Teams Acme", "ownerLogin": "acme",
            "htmlUrl": "https://github.com/apps/termloop-teams-acme",
            "installUrl": "https://github.com/apps/termloop-teams-acme/installations/new",
        })
    );
    assert_eq!(completed["app"], status["app"]);
    let rows = status["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["projectName"].as_str().unwrap(),
                row["installation"].as_str().unwrap(),
                row.get("reason").and_then(Value::as_str),
                row.get("contentsPermission").and_then(Value::as_str),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            ("installed", "installed", None, Some("readOnly")),
            ("elsewhere", "notInstalled", None, None),
            ("no-remote", "unknown", Some("repositoryUnknown"), None),
        ]
    );

    let state_document = std::fs::read_to_string(root.0.join("state.json")).unwrap();
    let removed = core.plan_github_app_removal().unwrap().execute().unwrap();
    for shown in [begun, completed, status, removed, json!(state_document)] {
        let shown = shown.to_string();
        for secret in [
            "PRIVATE KEY",
            "client-secret-value",
            "webhook-secret-value",
            "one-time-code",
        ] {
            assert!(!shown.contains(secret), "{secret}");
        }
    }
    assert_eq!(
        core.plan_github_app_status().observe()["state"],
        "notConfigured"
    );
    assert!(GitHubAppStore::new(&root.0).load().unwrap().is_none());
    begin(&mut core, NOW).unwrap();
}

#[test]
fn an_unusable_app_is_shown_and_can_be_removed() {
    let root = Root::new("github-app-unusable");
    let mut core = runtime_with(&root.0, creating_github());
    core.github_client.as_ref().unwrap().app().mark_unusable();
    assert_eq!(core.plan_github_app_status().observe()["state"], "unusable");
    assert_eq!(
        refusal(begin(&mut core, NOW)),
        GitHubAppRefusal::AlreadyConfigured
    );
    core.plan_github_app_removal().unwrap().execute().unwrap();
    begin(&mut core, NOW).unwrap();
}
