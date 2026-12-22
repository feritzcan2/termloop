use super::*;
use crate::test_support;

struct Fixture {
    root: PathBuf,
    runner: GitRunner,
    base: ObjectId,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const IDENTITY: (&str, &str) = ("team[bot]", "41+team[bot]@users.noreply.github.com");

impl Fixture {
    /// A Project repository on `feature`, and a bare remote holding the same
    /// commit on `feature` and `main`.
    fn new() -> Self {
        let runner = GitRunner::discover().unwrap();
        let root = std::env::temp_dir().join(format!(
            "termloop-gitio-prepared-{}",
            termloop_platform::generate_opaque_id()
        ));
        let project = root.join("project");
        std::fs::create_dir_all(project.join("src")).unwrap();
        let mut fixture = Self {
            runner,
            root,
            base: ObjectId::from_hex(vec![b'0'; 40]).unwrap(),
        };
        fixture.git(&project, &["init", "--quiet", "--initial-branch=feature"]);
        std::fs::write(project.join("src/app.txt"), "broken\n").unwrap();
        std::fs::write(project.join("old.txt"), "old\n").unwrap();
        std::fs::write(project.join(".gitignore"), "build/\n*.log\n").unwrap();
        std::fs::write(project.join("src/.gitignore"), "generated\n").unwrap();
        std::fs::write(
            project.join(".gitattributes"),
            "*.bin filter=lfs\n*.bat eol=crlf\n",
        )
        .unwrap();
        test_support::commit_all(&fixture.runner, &project, "base").unwrap();
        fixture.base = fixture.id(&project, "HEAD");
        fixture.git(&fixture.root, &["init", "--quiet", "--bare", "remote.git"]);
        for branch in ["feature", "main"] {
            fixture.push_from_project(&format!("HEAD:refs/heads/{branch}"));
        }
        fixture
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn remote(&self) -> PathBuf {
        self.root.join("remote.git")
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let outcome = self
            .runner
            .checked(GitOperation::CreateRef, cwd, args.iter().copied())
            .unwrap_or_else(|error| panic!("{args:?}: {error}"));
        String::from_utf8(outcome.stdout).unwrap()
    }

    fn push_from_project(&self, refspec: &str) {
        let remote = self.remote();
        self.git(
            &self.project(),
            &["push", "--quiet", remote.to_str().unwrap(), refspec],
        );
    }

    fn id(&self, repository: &Path, revision: &str) -> ObjectId {
        let id = self.git(repository, &["rev-parse", revision]);
        ObjectId::from_hex(id.trim().into()).unwrap()
    }

    fn refs(&self) -> String {
        self.git(
            &self.remote(),
            &["for-each-ref", "--format=%(refname) %(objectname)"],
        )
    }

    fn prepare(&self) -> PreparedRepository<'_> {
        let directory = self.root.join(termloop_platform::generate_opaque_id());
        std::fs::create_dir(&directory).unwrap();
        self.runner
            .prepare_repository(&directory, &self.project().join(".git"), &self.base)
            .unwrap()
    }

    fn make_commit(
        &self,
        repository: &PreparedRepository<'_>,
        changes: &[PreparedChange],
    ) -> ObjectId {
        repository
            .make_commit(changes, &identity(), "fix: it\n\nTermLoop-Step: x\n")
            .unwrap()
    }
}

fn write_script(directory: &Path, name: &str, body: &str) {
    std::fs::create_dir_all(directory).unwrap();
    termloop_platform::test_support::write_cli_fixture(directory, name, body, body).unwrap();
}

fn identity() -> CommitIdentity {
    CommitIdentity {
        name: IDENTITY.0.into(),
        email: IDENTITY.1.into(),
    }
}

fn write(path: &str, content: &[u8]) -> PreparedChange {
    PreparedChange {
        path: path.into(),
        content: Some((PreparedFileMode::Regular, content.to_vec())),
    }
}

#[test]
fn one_commit_is_made_and_moves_only_its_branch() {
    let fixture = Fixture::new();
    // Neither the Project's hooks nor its configuration may have a say.
    let project = fixture.project();
    let marker = fixture.root.join("hook-ran");
    let hook = format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display());
    for name in ["pre-commit", "commit-msg", "pre-push", "post-commit"] {
        write_script(&project.join(".git/hooks"), name, &hook);
    }
    fixture.git(&project, &["config", "core.hooksPath", ".git/hooks"]);
    fixture.git(&project, &["config", "user.name", "A Person"]);
    fixture.git(&project, &["config", "commit.gpgSign", "true"]);

    let repository = fixture.prepare();
    let binary = [0_u8, 255, 13, 10];
    let commit = fixture.make_commit(
        &repository,
        &[
            write("src/app.txt", b"fixed\n"),
            write("new/deep/data", &binary),
            PreparedChange {
                path: "run.sh".into(),
                content: Some((PreparedFileMode::Executable, b"#!/bin/sh\n".to_vec())),
            },
            PreparedChange {
                path: "old.txt".into(),
                content: None,
            },
        ],
    );
    let target = PushTarget::local_for_tests(&fixture.remote(), "feature").unwrap();
    assert_eq!(
        repository.push(&commit, &target).unwrap(),
        PushOutcome::Pushed
    );
    assert_eq!(
        fixture.refs(),
        format!(
            "refs/heads/feature {}\nrefs/heads/main {}\n",
            commit.as_hex(),
            fixture.base.as_hex()
        )
    );
    let remote = fixture.remote();
    assert_eq!(
        fixture.git(
            &remote,
            &["log", "-1", "--format=%an|%ae|%cn|%ce|%P|%G?|%B", "feature"]
        ),
        format!(
            "{0}|{1}|{0}|{1}|{2}|N|fix: it\n\nTermLoop-Step: x\n\n",
            IDENTITY.0,
            IDENTITY.1,
            fixture.base.as_hex()
        )
    );
    assert_eq!(
        fixture.git(
            &remote,
            &["ls-tree", "-r", "--format=%(objectmode) %(path)", "feature"]
        ),
        "100644 .gitattributes\n100644 .gitignore\n100644 new/deep/data\n100755 run.sh\n\
         100644 src/.gitignore\n100644 src/app.txt\n"
    );
    assert_eq!(
        fixture.git(&remote, &["cat-file", "-s", "feature:new/deep/data"]),
        "4\n"
    );
    assert!(!marker.exists());
    // The Project itself saw nothing of it.
    assert_eq!(fixture.id(&project, "HEAD"), fixture.base);
    assert_eq!(fixture.git(&project, &["status", "--porcelain"]), "");
    assert!(!fixture.runner.commit_exists(&project, &commit).unwrap());
}

#[test]
fn a_moved_or_missing_branch_refuses_the_push() {
    let fixture = Fixture::new();
    let project = fixture.project();
    let repository = fixture.prepare();
    let commit = fixture.make_commit(&repository, &[write("src/app.txt", b"fixed\n")]);
    let target = PushTarget::local_for_tests(&fixture.remote(), "feature").unwrap();

    // Someone pushed meanwhile.
    test_support::commit_empty(&fixture.runner, &project, "newer").unwrap();
    fixture.push_from_project("HEAD:refs/heads/feature");
    let before = fixture.refs();
    assert_eq!(
        repository.push(&commit, &target).unwrap(),
        PushOutcome::Moved
    );
    assert_eq!(fixture.refs(), before);

    // Someone deleted the branch: it is not created again.
    fixture.push_from_project(":refs/heads/feature");
    assert_eq!(
        repository.push(&commit, &target).unwrap(),
        PushOutcome::Moved
    );
    assert!(!fixture.refs().contains("feature"));

    // Only a step of one commit from the base is ever pushed.
    test_support::commit_empty(&fixture.runner, &project, "newest").unwrap();
    let grandchild = fixture.id(&project, "HEAD");
    assert!(repository.push(&grandchild, &target).is_err());
}

#[test]
fn a_new_branch_is_created_and_an_existing_one_is_left_alone() {
    let fixture = Fixture::new();
    fixture.project();
    let repository = fixture.prepare();
    let commit = fixture.make_commit(&repository, &[write("src/app.txt", b"new\n")]);
    let target = |branch: &str| PushTarget::local_for_tests(&fixture.remote(), branch).unwrap();
    let before = fixture.refs();
    assert_eq!(
        repository
            .push_new_branch(&commit, &target("feature"))
            .unwrap(),
        PushOutcome::Moved
    );
    assert_eq!(fixture.refs(), before);
    assert_eq!(
        repository
            .push_new_branch(&commit, &target("termloop/1-new"))
            .unwrap(),
        PushOutcome::Pushed
    );
    assert_eq!(fixture.id(&fixture.remote(), "termloop/1-new"), commit);
    // Not even a second time with the same commit.
    let other = fixture.prepare();
    let another = fixture.make_commit(&other, &[write("src/app.txt", b"other\n")]);
    assert_eq!(
        other
            .push_new_branch(&another, &target("termloop/1-new"))
            .unwrap(),
        PushOutcome::Moved
    );
}

#[test]
fn a_refusing_remote_and_an_unreachable_one_are_told_apart() {
    let fixture = Fixture::new();
    let repository = fixture.prepare();
    let commit = fixture.make_commit(&repository, &[write("src/app.txt", b"fixed\n")]);
    write_script(
        &fixture.remote().join("hooks"),
        "pre-receive",
        "#!/bin/sh\necho secret-policy >&2\nexit 1\n",
    );
    let target = PushTarget::local_for_tests(&fixture.remote(), "feature").unwrap();
    let before = fixture.refs();
    assert_eq!(
        repository.push(&commit, &target).unwrap(),
        PushOutcome::Rejected
    );
    assert_eq!(fixture.refs(), before);
    let gone = PushTarget::local_for_tests(&fixture.root.join("none"), "feature").unwrap();
    assert!(repository.push(&commit, &gone).is_err());
}

#[test]
fn a_result_that_differs_from_what_was_asked_is_refused() {
    let fixture = Fixture::new();
    // A file that takes the place of a folder would silently drop it.
    let repository = fixture.prepare();
    assert!(
        repository
            .make_commit(&[write("src", b"x")], &identity(), "fix: x\n")
            .is_err()
    );
    // Git's own path rules hold as well.
    for path in [
        ".git/hooks/pre-commit",
        "a/.GIT/config",
        "../outside",
        "/absolute",
        "a//b",
        "a/./b",
        "git~1/config",
        ".g\u{200c}it/config",
    ] {
        let repository = fixture.prepare();
        assert!(
            repository
                .make_commit(&[write(path, b"x")], &identity(), "fix: x\n")
                .is_err(),
            "{path}"
        );
    }
}

#[test]
fn the_commit_s_own_ignore_and_attribute_rules_are_read() {
    let fixture = Fixture::new();
    std::fs::write(fixture.project().join(".git/info/exclude"), "*.secret\n").unwrap();
    let repository = fixture.prepare();
    let paths = [
        "build/out.o",
        "x.log",
        "src/generated",
        "generated",
        "src/new.rs",
        "a.secret",
    ]
    .map(str::to_owned);
    assert_eq!(
        repository.ignored(&paths).unwrap(),
        ["build/out.o", "x.log", "src/generated"]
    );
    assert!(repository.ignored(&["a".into()]).unwrap().is_empty());
    assert_eq!(
        repository
            .converted(&["a.bin".into(), "b.txt".into(), "c.bat".into()])
            .unwrap(),
        ["a.bin", "c.bat"]
    );
    // Reading the rules does not change what is committed.
    let commit = fixture.make_commit(&repository, &[write("src/new.rs", b"x\n")]);
    assert_eq!(repository.changed_paths(&commit).unwrap().len(), 1);
    assert!(
        repository
            .tracked_entries()
            .unwrap()
            .iter()
            .any(|entry| entry.path == b"src/app.txt" && entry.mode == "100644")
    );
}

#[test]
fn a_github_target_is_exact_and_never_prints_its_secret() {
    let secret = || SecureSecret::new(b"basic c2VjcmV0".to_vec()).unwrap();
    let target = PushTarget::github("octo-org", "my.repo", "feature/x", secret()).unwrap();
    assert_eq!(target.location, "https://github.com/octo-org/my.repo.git");
    assert_eq!(target.branch.as_bytes(), b"refs/heads/feature/x");
    let printed = format!("{target:?}");
    assert!(!printed.contains("c2VjcmV0") && !printed.contains("octo"));
    for (owner, repository, branch) in [
        ("octo/x", "repo", "feature"),
        ("octo", "re po", "feature"),
        ("octo", "..", "feature"),
        ("octo@host", "repo", "feature"),
        ("octo", "repo", "a..b"),
        ("octo", "repo", "a:refs/heads/main"),
        ("octo", "repo", "a b"),
        ("octo", "repo", ""),
    ] {
        assert!(PushTarget::github(owner, repository, branch, secret()).is_err());
    }
    let header = SecureSecret::new(b"basic x\r\nX-Evil: 1".to_vec()).unwrap();
    assert!(PushTarget::github("octo", "repo", "feature", header).is_err());
}

#[test]
fn no_configuration_of_the_user_reaches_a_command() {
    let fixture = Fixture::new();
    let repository = fixture.prepare();
    let outcome = repository
        .run(
            GitOperation::RepositoryIdentity,
            ["config", "--list", "--show-scope"],
            None,
        )
        .unwrap();
    let listed = String::from_utf8(outcome.stdout).unwrap();
    assert!(
        listed
            .lines()
            .all(|line| line.starts_with("local\t") || line.starts_with("command\t")),
        "{listed}"
    );
    assert!(listed.contains("command\tcredential.helper=\n"));
    assert!(!listed.to_ascii_lowercase().contains("extraheader"));
}
