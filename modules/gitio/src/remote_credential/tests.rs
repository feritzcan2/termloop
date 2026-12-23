use std::path::PathBuf;

use super::*;
use crate::{CloneSource, GitRefName, PrivateFetch};

const HEADER: &str = "basic aW52ZW50ZWQ=";

/// A Git that writes down what it was given, and gets no access.
fn refusing_git() -> (PathBuf, GitRunner) {
    let root = std::env::temp_dir().join(format!(
        "termloop-gitio-credential-{}",
        termloop_platform::generate_opaque_id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let program = termloop_platform::test_support::write_cli_fixture(
        &root,
        "git",
        "#!/bin/sh\n\
         if [ \"$1\" = --version ]; then echo 'git version 2.50.0'; exit 0; fi\n\
         printf '%s\\n' \"$@\" > \"$0.args\"\n\
         env > \"$0.env\"\n\
         echo \"fatal: could not read Username for 'https://github.com': terminal prompts disabled\" >&2\n\
         exit 128\n",
        "@echo off\r\n\
         if \"%1\"==\"--version\" (echo git version 2.50.0& exit /b 0)\r\n\
         echo %*> \"%~f0.args\"\r\n\
         set> \"%~f0.env\"\r\n\
         echo fatal: could not read Username: terminal prompts disabled>&2\r\n\
         exit /b 128\r\n",
    )
    .unwrap();
    let runner = GitRunner::discover_program(program.into_os_string()).unwrap();
    (root, runner)
}

fn seen(root: &Path, what: &str) -> String {
    std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().ends_with(what))
        .map(|path| std::fs::read_to_string(path).unwrap())
        .unwrap()
}

fn credential() -> GitHubReadCredential {
    GitHubReadCredential::new(
        "acme",
        "widgets",
        SecureSecret::new(HEADER.as_bytes().to_vec()).unwrap(),
    )
    .unwrap()
}

/// The credential is in the environment, no other helper is asked, and
/// nothing of it is an argument.
fn assert_only_the_credential(root: &Path) {
    let environment = seen(root, ".env");
    for expected in [
        "=http.https://github.com/.extraHeader",
        "=credential.helper",
        "GIT_ALLOW_PROTOCOL=https",
        &format!("=AUTHORIZATION: {HEADER}"),
    ] {
        assert!(environment.contains(expected), "{expected}");
    }
    let arguments = seen(root, ".args");
    assert!(!arguments.contains(HEADER) && !arguments.contains("AUTHORIZATION"));
    assert!(arguments.contains("https://github.com/acme/widgets.git"));
}

#[test]
fn a_fetch_reads_the_repository_of_its_credential_and_nothing_else() {
    let (root, runner) = refusing_git();
    let destination = GitRefName::from_bytes(b"refs/termloop/x".to_vec()).unwrap();
    let fetches = [PrivateFetch::pull_request_head(7, destination).unwrap()];
    let fetch = |runner: &GitRunner| runner.fetch_private_refs(&root, b"origin", &fetches);
    let with = runner.clone().with_read_credential(Some(credential()));
    // A refused credential is not "GitHub is unreachable".
    assert!(matches!(
        fetch(&with),
        Err(GitError::PermissionDenied { .. })
    ));
    assert_only_the_credential(&root);
    assert!(!seen(&root, ".args").contains("origin"));

    // Without one, everything is as it always was.
    assert!(matches!(fetch(&runner), Err(GitError::RemoteUnavailable)));
    assert!(seen(&root, ".args").contains("origin"));
    assert!(!seen(&root, ".env").contains("extraHeader"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_clone_passes_its_credential_through_the_environment() {
    let (root, runner) = refusing_git();
    let source = CloneSource::https("https://github.com/acme/widgets.git").unwrap();
    let failure = runner
        .with_read_credential(Some(credential()))
        .clone_repository(&source, &root.join("new"), Duration::from_secs(20))
        .unwrap_err();
    assert!(matches!(failure, GitError::RemoteRepositoryNotFound));
    assert_only_the_credential(&root);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_credential_is_never_printed_and_names_one_plain_repository() {
    let runner = GitRunner::discover()
        .unwrap()
        .with_read_credential(Some(credential()));
    for text in [format!("{runner:?}"), format!("{:?}", credential())] {
        assert!(
            text.contains("redacted") && !text.contains("aW52"),
            "{text}"
        );
    }
    let secret = |value: &str| SecureSecret::new(value.as_bytes().to_vec()).unwrap();
    assert!(GitHubReadCredential::new("acme", "../x", secret(HEADER)).is_err());
    assert!(GitHubReadCredential::new("-acme", "widgets", secret(HEADER)).is_err());
    assert!(GitHubReadCredential::new("acme", "widgets", secret("a\r\nb: c")).is_err());
}
