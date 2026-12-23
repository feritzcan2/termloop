use termloop_providers::github_app_test_support::{
    FakeGitHubAppApi, TEST_ACCESS_TOKEN, answer, answer_to_ada,
};

use super::super::tests::{Root, github_checkout, runtime_with};
use super::*;

/// GitHub showing the stored token `listed`.
fn core(name: &str, listed: Option<Value>) -> (Root, CoreRuntime) {
    let api = FakeGitHubAppApi::new(move |request| {
        if request.path.starts_with("/user/repos?") {
            match &listed {
                Some(listed) => answer(200, listed.clone()),
                None => answer(403, Value::Null),
            }
        } else {
            answer_to_ada(request)
        }
    });
    let root = Root::new(name);
    let mut core = runtime_with(&root.0, api);
    core.configure_github_tokens(&root.0).unwrap();
    (root, core)
}

fn add_token(core: &CoreRuntime) -> Value {
    core.plan_github_token_addition(
        json!({ "repository": "acme/widgets", "token": TEST_ACCESS_TOKEN }),
    )
    .unwrap()
    .execute()
    .unwrap()
}

#[test]
fn repositories_come_by_owner_and_say_which_are_projects() {
    let (root, mut core) = core(
        "github-repository-list",
        Some(json!([
            { "full_name": "acme/widgets", "private": true },
            { "full_name": "acme/site", "private": false },
        ])),
    );
    assert_eq!(
        core.plan_github_repository_list().execute(),
        json!({ "connected": false, "owners": [], "failures": [] })
    );
    add_token(&core);
    let folder = root.0.join("widgets");
    std::fs::create_dir_all(&folder).unwrap();
    github_checkout(&folder, "acme/widgets");
    let project = core
        .handle(
            "project.create",
            json!({ "name": "widgets", "folderPath": folder.to_str().unwrap() }),
        )
        .unwrap();
    let answer = core.plan_github_repository_list().execute();
    assert_eq!(
        answer,
        json!({ "connected": true, "failures": [], "owners": [
            { "owner": "acme", "repositories": [
                { "repository": "acme/site", "private": false },
                { "repository": "acme/widgets", "private": true, "projectId": project["id"] },
            ]},
        ]})
    );
    let state = std::fs::read_to_string(root.0.join("state.json")).unwrap_or_default();
    let tokens = std::fs::read_to_string(root.0.join("github-tokens/tokens.json")).unwrap();
    for kept in [state, tokens] {
        assert!(!kept.contains("acme/site"), "the names are not stored");
    }
}

#[test]
fn a_token_that_sees_only_public_repositories_is_marked_everywhere() {
    let public = json!([{ "full_name": "acme/site", "private": false }]);
    let (_root, core) = core("github-repository-only-public", Some(public));
    let added = add_token(&core);
    assert_eq!(added["token"]["onlyPublicRepositories"], true);
    let status = core.plan_github_app_status().observe();
    assert_eq!(status["tokens"][0]["onlyPublicRepositories"], true);
    let list = core.plan_github_repository_list().execute();
    assert_eq!(list["owners"][0]["onlyPublicRepositories"], true);

    // As after a restart: the status asks GitHub again by itself.
    let app = core.github_client.as_ref().unwrap().app();
    let document = termloop_providers::stored_tokens_to_private_document(&app.stored_tokens());
    app.use_stored_tokens(
        termloop_providers::stored_tokens_from_private_document(&document.unwrap()).unwrap(),
    );
    let status = core.plan_github_app_status().observe();
    assert_eq!(status["tokens"][0]["onlyPublicRepositories"], true);
}

#[test]
fn a_failing_source_is_named() {
    let (_root, core) = core("github-repository-failure", None);
    let added = add_token(&core);
    assert!(added["token"].get("onlyPublicRepositories").is_none());
    assert_eq!(
        core.plan_github_repository_list().execute(),
        json!({ "connected": true, "owners": [], "failures": [
            { "source": "token", "owner": "acme", "reason": "refused" },
        ]})
    );
}
