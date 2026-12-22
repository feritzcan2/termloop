mod support;

use std::path::{Path, PathBuf};

use support::TestRepository;
use termloop_gitio::{GitError, GitRefName, GitRunner, ObjectId, PrivateFetch};

fn runner() -> GitRunner {
    GitRunner::discover().unwrap()
}

fn oid(repository: &TestRepository, revision: &str) -> ObjectId {
    let output = repository.git(["rev-parse", revision]);
    ObjectId::from_hex(output.stdout.trim_ascii().to_vec()).unwrap()
}

fn private_ref(name: &str) -> GitRefName {
    GitRefName::from_bytes(format!("refs/termloop/evaluation/{name}").into_bytes()).unwrap()
}

fn common_dir(repository: &TestRepository) -> PathBuf {
    runner()
        .inspect_repository(repository.root())
        .unwrap()
        .common_dir
}

/// A repository whose `origin` holds `main`, `release` and pull request 7.
fn with_remote() -> (TestRepository, TestRepository, ObjectId) {
    let upstream = TestRepository::init("detached-upstream");
    upstream.create_commit("base");
    upstream.git(["branch", "release"]);
    let repository = TestRepository::init("detached-clone");
    repository.git([
        "remote".as_ref(),
        "add".as_ref(),
        "origin".as_ref(),
        upstream.root().as_os_str(),
    ]);
    repository.git(["pull", "--quiet", "origin", "main"]);
    upstream.git(["checkout", "--quiet", "-b", "feature"]);
    upstream.create_commit_at("change.txt", "change\n");
    let head = oid(&upstream, "HEAD");
    upstream.git(["update-ref", "refs/pull/7/head", "HEAD"]);
    upstream.git(["checkout", "--quiet", "main"]);
    upstream.git(["branch", "-D", "feature"]);
    (upstream, repository, head)
}

#[test]
fn a_pull_request_head_is_fetched_to_a_private_ref_only() {
    let (_upstream, repository, head) = with_remote();
    let runner = runner();
    assert!(!runner.commit_exists(repository.root(), &head).unwrap());
    let before = repository
        .git(["for-each-ref", "refs/heads", "refs/remotes"])
        .stdout;
    runner
        .fetch_private_refs(
            repository.root(),
            b"origin",
            &[
                PrivateFetch::pull_request_head(7, private_ref("1/head")).unwrap(),
                PrivateFetch::branch("release", private_ref("1/branch-0")).unwrap(),
            ],
        )
        .unwrap();
    assert!(runner.commit_exists(repository.root(), &head).unwrap());
    assert_eq!(
        runner
            .resolve_ref(repository.root(), &private_ref("1/head"))
            .unwrap(),
        Some(head.clone())
    );
    // No branch or remote-tracking ref moved, and no `FETCH_HEAD` appeared.
    assert_eq!(
        repository
            .git(["for-each-ref", "refs/heads", "refs/remotes"])
            .stdout,
        before
    );
    let base = oid(&repository, "refs/termloop/evaluation/1/branch-0");
    assert_eq!(
        runner
            .nearest_merge_base(repository.root(), &head, std::slice::from_ref(&base))
            .unwrap(),
        Some(base.clone())
    );
    assert_eq!(
        runner.first_parent(repository.root(), &head).unwrap(),
        Some(base.clone())
    );
    assert_eq!(runner.first_parent(repository.root(), &base).unwrap(), None);
}

#[test]
fn missing_and_unreachable_remotes_are_typed_and_other_destinations_refused() {
    let (_upstream, repository, head) = with_remote();
    let runner = runner();
    let fetch = |number| [PrivateFetch::pull_request_head(number, private_ref("1/head")).unwrap()];
    assert!(matches!(
        runner.fetch_private_refs(repository.root(), b"origin", &fetch(8)),
        Err(GitError::RemoteRefMissing)
    ));
    assert!(matches!(
        runner.fetch_private_refs(repository.root(), b"missing", &fetch(7)),
        Err(GitError::RemoteUnavailable)
    ));
    let absent = ObjectId::from_hex(vec![b'a'; 40]).unwrap();
    assert!(matches!(
        runner.fetch_private_commit(
            repository.root(),
            b"origin",
            &absent,
            &private_ref("1/head")
        ),
        Err(GitError::RemoteRefMissing | GitError::RemoteUnavailable)
    ));
    let branch = GitRefName::from_bytes(b"refs/heads/main".to_vec()).unwrap();
    assert!(PrivateFetch::pull_request_head(7, branch.clone()).is_err());
    assert!(
        runner
            .fetch_private_commit(repository.root(), b"origin", &head, &branch)
            .is_err()
    );
    for remote in [&b""[..], b"--upload-pack=x", b"ext::sh -c id"] {
        assert!(matches!(
            runner.fetch_private_refs(repository.root(), remote, &fetch(7)),
            Err(GitError::ParseFailed { .. })
        ));
    }
}

fn entries(path: &Path) -> Vec<String> {
    let mut names = std::fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    names
}

#[test]
fn a_reset_leaves_exactly_the_commit_and_nothing_from_before() {
    let repository = TestRepository::init("detached-reset");
    repository.create_commit("one");
    let first = oid(&repository, "HEAD");
    repository.create_commit_at(".gitignore", "build/\n");
    repository.create_commit("two");
    let second = oid(&repository, "HEAD");
    let runner = runner();
    let slot = repository.fixture_root().join("slot");
    runner
        .add_detached_worktree(repository.root(), &slot, &second)
        .unwrap();
    assert!(runner.is_detached_at(&slot, &second).unwrap());
    assert!(matches!(
        runner.add_detached_worktree(repository.root(), &slot, &second),
        Err(GitError::PathConflict)
    ));

    std::fs::write(slot.join("tracked.txt"), "changed\n").unwrap();
    std::fs::write(slot.join("untracked.txt"), "left\n").unwrap();
    std::fs::create_dir_all(slot.join("build")).unwrap();
    std::fs::write(slot.join("build/ignored.o"), "left\n").unwrap();
    std::fs::create_dir_all(slot.join("nested/.git")).unwrap();
    std::fs::write(slot.join("nested/.git/HEAD"), "ref: refs/heads/x\n").unwrap();

    runner
        .reset_detached_worktree(&slot, &common_dir(&repository), &first)
        .unwrap();
    assert!(runner.is_detached_at(&slot, &first).unwrap());
    assert_eq!(entries(&slot), [".git", "tracked.txt"]);
    assert_eq!(
        std::fs::read_to_string(slot.join("tracked.txt")).unwrap(),
        "one\n"
    );
    // The main checkout never moved.
    assert_eq!(oid(&repository, "HEAD"), second);

    // A checkout deleted behind Git's back is added again at the same path.
    std::fs::remove_dir_all(&slot).unwrap();
    runner
        .add_detached_worktree(repository.root(), &slot, &second)
        .unwrap();
    assert!(runner.is_detached_at(&slot, &second).unwrap());
}

#[test]
fn a_reset_refuses_everything_but_a_linked_worktree_of_the_named_repository() {
    let repository = TestRepository::init("detached-refuse");
    repository.create_commit("one");
    let commit = oid(&repository, "HEAD");
    let common = common_dir(&repository);
    let runner = runner();
    std::fs::write(repository.root().join("precious.txt"), "keep\n").unwrap();
    // A plain directory resolves to the repository around it.
    let inside = repository.root().join("inside");
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::write(inside.join("precious.txt"), "keep\n").unwrap();
    for target in [inside.as_path(), repository.root()] {
        assert!(matches!(
            runner.reset_detached_worktree(target, &common, &commit),
            Err(GitError::MissingRegistration)
        ));
    }
    let other = TestRepository::init("detached-refuse-other");
    other.create_commit("one");
    let foreign = other.fixture_root().join("slot");
    runner
        .add_detached_worktree(other.root(), &foreign, &oid(&other, "HEAD"))
        .unwrap();
    assert!(matches!(
        runner.reset_detached_worktree(&foreign, &common, &commit),
        Err(GitError::MissingRegistration)
    ));
    assert!(repository.root().join("precious.txt").exists());
    assert!(inside.join("precious.txt").exists());
}

#[test]
fn hooks_a_commit_carries_never_run() {
    let repository = TestRepository::init("detached-hooks");
    std::fs::create_dir_all(repository.root().join("hooks")).unwrap();
    std::fs::write(
        repository.root().join("hooks/post-checkout"),
        "#!/bin/sh\ntouch \"$(git rev-parse --git-common-dir)/hook-ran\"\n",
    )
    .unwrap();
    repository.git(["add", "--", "hooks/post-checkout"]);
    repository.git(["update-index", "--chmod=+x", "hooks/post-checkout"]);
    repository.git(["commit", "-m", "hooks"]);
    repository.git(["config", "core.hooksPath", "hooks"]);
    let commit = oid(&repository, "HEAD");
    let marker = common_dir(&repository).join("hook-ran");
    let slot = repository.fixture_root().join("slot");
    let runner = runner();
    runner
        .add_detached_worktree(repository.root(), &slot, &commit)
        .unwrap();
    runner
        .reset_detached_worktree(&slot, &common_dir(&repository), &commit)
        .unwrap();
    assert!(!marker.exists());
    // The same checkout with the repository's hooks on does run it.
    repository.git([
        "-c".as_ref(),
        "core.hooksPath=hooks".as_ref(),
        "-C".as_ref(),
        slot.as_os_str(),
        "checkout".as_ref(),
        "--quiet".as_ref(),
        "--detach".as_ref(),
    ]);
    assert!(marker.exists());
}
