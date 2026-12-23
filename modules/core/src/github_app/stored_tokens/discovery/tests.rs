use termloop_providers::GitHubActor;
use termloop_providers::github_app_test_support::{
    FakeGitHubAppApi, SeenRequest, TEST_ACCESS_TOKEN, answer, answer_to_ada,
};

use super::super::super::tests::{Root, github_checkout, runtime_with};
use super::*;

fn listed(slugs: &[&str]) -> Value {
    slugs
        .iter()
        .map(|slug| {
            json!({
                "full_name": slug, "private": !slug.ends_with("-public"),
                "permissions": { "pull": true, "push": !slug.ends_with("-public") },
            })
        })
        .collect()
}

/// GitHub showing these repositories, in one page.
fn github(slugs: &'static [&'static str]) -> Arc<FakeGitHubAppApi> {
    FakeGitHubAppApi::new(move |request| {
        if request.path.starts_with("/user/repos?") {
            answer(200, listed(slugs))
        } else {
            answer_to_ada(request)
        }
    })
}

fn core(name: &str, api: Arc<FakeGitHubAppApi>) -> (Root, CoreRuntime) {
    let root = Root::new(name);
    let mut core = runtime_with(&root.0, api);
    core.configure_github_tokens(&root.0).unwrap();
    (root, core)
}

fn discover(core: &CoreRuntime, owner: Option<&str>) -> Result<Value, CoreError> {
    let mut params = json!({ "token": format!("{TEST_ACCESS_TOKEN}\n") });
    if let Some(owner) = owner {
        params["owner"] = owner.into();
    }
    core.plan_github_token_discovery(params)?.execute()
}

fn choose(core: &CoreRuntime, id: &Value, owners: &[&str]) -> Result<Value, CoreError> {
    core.plan_github_token_choice(&json!({ "id": id, "owners": owners }))?
        .execute()
}

fn refusal(result: Result<Value, CoreError>) -> GitHubTokenRefusal {
    match result {
        Err(CoreError::GitHubTokenRefused(refusal)) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn actor(core: &CoreRuntime, slug: &str) -> GitHubActor {
    core.github_client
        .as_ref()
        .unwrap()
        .write_actor(&GitHubRepository::from_slug(slug).unwrap())
        .unwrap()
}

fn document(root: &Root) -> Option<String> {
    std::fs::read_to_string(root.0.join("github-tokens/tokens.json")).ok()
}

const SEVERAL: &[&str] = &[
    "ada/notes",
    "acme/site-public",
    "acme/widgets",
    "umbrella/x",
];

#[test]
fn one_owners_token_is_stored_at_once_with_what_it_sees() {
    let (root, mut core) = core(
        "github-discover-one",
        github(&["acme/site-public", "acme/widgets"]),
    );
    let folder = root.0.join("widgets");
    std::fs::create_dir_all(&folder).unwrap();
    github_checkout(&folder, "acme/widgets");
    core.handle(
        "project.create",
        json!({ "name": "widgets", "folderPath": folder.to_str().unwrap() }),
    )
    .unwrap();
    let project = core.store.projects()[0].id.clone();
    let answer = discover(&core, None).unwrap();
    assert_eq!(
        answer["owners"],
        json!([{ "owner": "acme", "repositories": [
            { "repository": "acme/site-public", "private": false, "write": "missing" },
            { "repository": "acme/widgets", "private": true, "write": "unknown", "projectId": project },
        ]}])
    );
    assert!(answer.get("choice").is_none() && answer.get("more").is_none());
    // Checked against the Project's repository, not the public one.
    assert_eq!(
        answer["tokens"][0]["repositories"][0]["repository"],
        "acme/widgets"
    );
    assert_eq!(actor(&core, "acme/widgets"), GitHubActor::Token(501));
    assert!(!answer.to_string().contains("invented"));
    assert_eq!(core.github_token_choices().held(), 0);
}

#[test]
fn several_owners_wait_for_a_choice_that_works_once() {
    let (root, core) = core("github-discover-several", github(SEVERAL));
    let answer = discover(&core, None).unwrap();
    let owners = answer["owners"].as_array().unwrap();
    assert_eq!(owners.len(), 3);
    assert_eq!(answer["choice"]["expiresInSeconds"], 300);
    assert!(answer.get("tokens").is_none());
    assert_eq!(document(&root), None, "nothing is on disk while it waits");
    assert_eq!(actor(&core, "acme/widgets"), GitHubActor::Personal);
    let shown = core.plan_github_app_status().observe().to_string();
    assert!(!shown.contains("umbrella"), "{shown}");
    for text in [answer.to_string(), shown] {
        assert!(!text.contains("invented"), "{text}");
    }

    let id = &answer["choice"]["id"];
    let chosen = choose(&core, id, &["ACME", "ada"]).unwrap();
    assert_eq!(chosen["owners"].as_array().unwrap().len(), 2);
    assert_eq!(chosen["tokens"].as_array().unwrap().len(), 2);
    assert!(!chosen.to_string().contains("umbrella"));
    assert_eq!(actor(&core, "acme/widgets"), GitHubActor::Token(501));
    assert_eq!(actor(&core, "ada/notes"), GitHubActor::Token(501));
    assert_eq!(actor(&core, "umbrella/x"), GitHubActor::Personal);
    assert_eq!(
        refusal(choose(&core, id, &["umbrella"])),
        GitHubTokenRefusal::ChoiceGone
    );
    assert_eq!(core.github_token_choices().held(), 0);

    // The same token for two owners: one goes, the other stays, also when it
    // is checked again meanwhile.
    let recheck = core
        .plan_github_token_recheck(&json!({ "owner": "acme" }))
        .unwrap();
    core.plan_github_token_removal(&json!({ "owner": "acme" }))
        .unwrap()
        .execute()
        .unwrap();
    assert_eq!(refusal(recheck.execute()), GitHubTokenRefusal::NotStored);
    assert_eq!(actor(&core, "acme/widgets"), GitHubActor::Personal);
    assert_eq!(actor(&core, "ada/notes"), GitHubActor::Token(501));
}

#[test]
fn a_waiting_token_goes_when_cancelled_too_old_replaced_or_wrongly_used() {
    let (root, mut core) = core("github-discover-waiting", github(SEVERAL));
    let id = |core: &CoreRuntime| discover(core, None).unwrap()["choice"]["id"].clone();
    let cancel = |core: &CoreRuntime, id: &Value| {
        core.plan_github_token_choice_cancellation(&json!({ "id": id }))
            .unwrap()
            .execute()
    };
    let cancelled = id(&core);
    assert_eq!(cancel(&core, &cancelled), json!({ "removed": true }));
    assert_eq!(cancel(&core, &cancelled), json!({ "removed": false }));
    assert_eq!(
        refusal(choose(&core, &cancelled, &["acme"])),
        GitHubTokenRefusal::ChoiceGone
    );

    // Only owners that were offered, and one try.
    let wrong = id(&core);
    assert!(matches!(
        choose(&core, &wrong, &["acme", "elsewhere"]),
        Err(CoreError::InvalidParams(_))
    ));
    assert_eq!(core.github_token_choices().held(), 0);
    for owners in [json!([]), json!("acme"), json!([1])] {
        assert!(
            core.plan_github_token_choice(&json!({ "id": wrong, "owners": owners }))
                .is_err()
        );
    }

    let ids = (0..=CHOICES_MAX).map(|_| id(&core)).collect::<Vec<_>>();
    assert_eq!(core.github_token_choices().held(), CHOICES_MAX);
    assert_eq!(
        refusal(choose(&core, &ids[0], &["acme"])),
        GitHubTokenRefusal::ChoiceGone
    );

    core.github_app.token_choices = PendingTokenChoices::with_lifetime(Duration::from_millis(30));
    let old = id(&core);
    assert_eq!(core.github_token_choices().held(), 1);
    std::thread::sleep(Duration::from_millis(60));
    // As the server does once the time is over.
    core.github_token_choices().drop_expired();
    assert_eq!(core.github_token_choices().held(), 0);
    assert_eq!(
        refusal(choose(&core, &old, &["acme"])),
        GitHubTokenRefusal::ChoiceGone
    );
    assert_eq!(document(&root), None);
}

#[test]
fn a_token_that_sees_nothing_or_not_the_owner_changes_nothing() {
    let (root, empty) = core("github-discover-none", github(&[]));
    assert_eq!(
        refusal(discover(&empty, None)),
        GitHubTokenRefusal::NoRepositoryVisible
    );
    assert_eq!(document(&root), None);

    let (root, several) = core("github-discover-replace", github(SEVERAL));
    discover(&several, Some("Acme")).unwrap();
    let before = document(&root).unwrap();
    assert_eq!(before.matches(TEST_ACCESS_TOKEN).count(), 1);
    assert_eq!(
        refusal(discover(&several, Some("elsewhere"))),
        GitHubTokenRefusal::OwnerNotVisible
    );
    assert_eq!(document(&root).unwrap(), before);
    assert_eq!(several.github_token_choices().held(), 0);
}

#[test]
fn a_cut_list_says_so_and_does_not_hide_the_owner_being_replaced() {
    let cut = |request: &SeenRequest| {
        if request.path.starts_with("/user/repos?") {
            answer(
                200,
                (0..50)
                    .map(|index| json!({ "full_name": format!("ada/r{index}"), "private": true }))
                    .collect(),
            )
        } else {
            answer_to_ada(request)
        }
    };
    let (_root, core) = core("github-discover-cut", FakeGitHubAppApi::new(cut));
    assert_eq!(discover(&core, None).unwrap()["more"], true);
    // Nothing known of acme names a repository to ask for.
    assert_eq!(
        refusal(discover(&core, Some("acme"))),
        GitHubTokenRefusal::OwnerNotVisible
    );
    core.plan_github_token_addition(
        json!({ "repository": "acme/widgets", "token": TEST_ACCESS_TOKEN }),
    )
    .unwrap()
    .execute()
    .unwrap();
    let replaced = discover(&core, Some("acme")).unwrap();
    assert_eq!(replaced["tokens"][0]["owner"], "acme");
    assert_eq!(replaced["owners"], json!([]));
}

#[test]
fn a_viewer_learns_no_repository_that_is_not_a_project() {
    let (root, mut core) = core("github-discover-viewer", github(&["acme/widgets"]));
    discover(&core, None).unwrap();
    let named = |core: &CoreRuntime| {
        core.plan_github_app_status()
            .observe_for_viewer()
            .to_string()
            .contains("acme/widgets")
    };
    assert!(!named(&core));
    let full = core.plan_github_app_status().observe();
    assert_eq!(
        full["tokens"][0]["repositories"][0]["repository"],
        "acme/widgets"
    );
    let folder = root.0.join("widgets");
    std::fs::create_dir_all(&folder).unwrap();
    github_checkout(&folder, "acme/widgets");
    let created = core
        .handle(
            "project.create",
            json!({ "name": "widgets", "folderPath": folder.to_str().unwrap() }),
        )
        .unwrap();
    let revision = core.state_revision();
    core.create_pull_request_task_source(
        "source-widgets".into(),
        created["id"].as_str().unwrap(),
        "Pull requests".into(),
        vec!["main".into()],
        "review",
        5,
        300,
        revision,
        1,
        false,
        false,
    )
    .unwrap();
    assert!(named(&core));
}
