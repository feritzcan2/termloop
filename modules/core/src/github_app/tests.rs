use termloop_providers::github_app_test_support::{TEST_APP_ID, test_app_registration};
use termloop_providers::{GitHubActor, GitHubClient, GitHubRepository, GitHubWriteFailure};
use termloop_terminal::TerminalService;

use super::*;

struct Root(PathBuf);

impl Root {
    fn new(name: &str) -> Self {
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
