use super::*;
use crate::test_support;

const IDENTITY: (&str, &str) = ("team[bot]", "41+team[bot]@users.noreply.github.com");
const SECRET: &str = "Basic c2VjcmV0LXRva2Vu";

/// A remote whose `develop` and `main` start at one commit, the Project's
/// clone of it, and a detached linked worktree of that, as the pool has.
struct Fixture {
    root: PathBuf,
    runner: GitRunner,
    repository: Option<AgentRepository>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Fixture {
    fn new() -> Self {
        let runner = GitRunner::discover().unwrap();
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "termloop-gitio-agent-{}",
            termloop_platform::generate_opaque_id()
        ));
        std::fs::create_dir_all(root.join("work")).unwrap();
        let fixture = Self {
            runner,
            root,
            repository: None,
        };
        fixture.at("work", &["init", "--quiet", "--initial-branch=main"]);
        fixture.write("a.txt", "1\n2\n3\n4\n5\n");
        fixture.write("b.txt", "base\n");
        fixture.at("work", &["add", "-A"]);
        fixture.at("work", &["commit", "--quiet", "-m", "base"]);
        fixture.at("work", &["branch", "develop"]);
        fixture.at("", &["init", "--quiet", "--bare", "remote.git"]);
        fixture.publish();
        fixture
    }

    fn at(&self, folder: &str, args: &[&str]) -> String {
        let output = test_support::git(&self.runner, &self.root.join(folder), args)
            .unwrap_or_else(|error| panic!("{args:?}: {error}"));
        String::from_utf8(output).unwrap().trim().to_owned()
    }

    fn write(&self, path: &str, content: &str) {
        std::fs::write(self.root.join("work").join(path), content).unwrap();
    }

    fn record(&self, path: &str, content: &str, message: &str) {
        self.write(path, content);
        self.at("work", &["add", "-A"]);
        self.at(
            "work",
            &[
                "commit",
                "--quiet",
                "--author=Dana <dana@example.invalid>",
                "-m",
                message,
            ],
        );
    }

    fn publish(&self) {
        let remote = self.root.join("remote.git");
        self.at(
            "work",
            &[
                "push",
                "--quiet",
                "--force",
                remote.to_str().unwrap(),
                "refs/heads/*:refs/heads/*",
            ],
        );
    }

    fn publish_pull_request(&self, number: u64) {
        let remote = self.root.join("remote.git");
        self.at(
            "work",
            &[
                "push",
                "--quiet",
                remote.to_str().unwrap(),
                &format!("feature:refs/pull/{number}/head"),
            ],
        );
    }

    /// `develop` gets the two commits of pull request 7 in one way.
    fn landed(&self, method: LandingMethod) -> (ObjectId, ObjectId) {
        self.at("work", &["checkout", "--quiet", "-b", "feature", "main"]);
        self.record("a.txt", "one\n2\n3\n4\n5\n", "Say one");
        self.record("new.txt", "new\n", "Add a file");
        let head = self.id("work", "HEAD");
        self.publish_pull_request(7);
        // Somebody else was faster, so nothing is a fast-forward.
        self.at("work", &["checkout", "--quiet", "develop"]);
        self.record("other.txt", "other\n", "Something else");
        match method {
            LandingMethod::Merge => {
                self.at("work", &["merge", "--no-ff", "-m", "Merge #7", "feature"]);
            }
            LandingMethod::Squash => {
                self.at("work", &["merge", "--squash", "feature"]);
                self.at("work", &["commit", "--quiet", "-m", "Say one (#7)"]);
            }
            LandingMethod::Rebase => {
                self.at("work", &["cherry-pick", "main..feature"]);
            }
        }
        let landed = self.id("work", "HEAD");
        self.at("work", &["branch", "-D", "feature"]);
        self.publish();
        (landed, head)
    }

    fn id(&self, folder: &str, revision: &str) -> ObjectId {
        let hex = self.at(folder, &["rev-parse", revision]);
        ObjectId::from_hex(hex.into_bytes()).unwrap()
    }

    fn source(&self) -> FetchSource {
        FetchSource::local_for_tests(&self.root.join("remote.git"))
    }

    fn start(&mut self) -> &AgentRepository {
        let remote = self.root.join("remote.git");
        // The Project has an old view of it, and settings that run things.
        self.at(
            "",
            &["clone", "--quiet", remote.to_str().unwrap(), "project"],
        );
        let ran = self.root.join("ran");
        for key in ["core.hooksPath", "core.sshCommand", "diff.external"] {
            self.at("project", &["config", key, ran.to_str().unwrap()]);
        }
        let slot = self.root.join("slot");
        let base = self.id("project", "HEAD");
        self.runner
            .add_detached_worktree(&self.root.join("project"), &slot, &base)
            .unwrap();
        std::fs::write(slot.join("left-over.txt"), "x").unwrap();
        let private = self.root.join("private");
        termloop_platform::ensure_private_directory(&private).unwrap();
        let repository = self
            .runner
            .agent_repository(
                &private,
                &self.root.join("project/.git"),
                &slot,
                &base,
                CommitIdentity {
                    name: IDENTITY.0.into(),
                    email: IDENTITY.1.into(),
                },
            )
            .unwrap();
        let found = repository
            .fetch(
                &self.source(),
                &["develop".into(), "main".into(), "gone".into()],
                &[7],
            )
            .unwrap();
        assert_eq!(found, ["develop", "main"]);
        let start = repository.followed_tip("develop").unwrap().unwrap();
        repository.start_at(&start).unwrap();
        assert!(!slot.join("left-over.txt").exists());
        self.repository = Some(repository);
        self.repository.as_ref().unwrap()
    }

    fn agent(&self, args: &[&str]) -> AgentGitOutput {
        let args = args
            .iter()
            .map(|part| (*part).to_owned())
            .collect::<Vec<_>>();
        let AgentGitCommand::Local(args) =
            AgentGitCommand::parse(&args, &["develop".into(), "main".into()]).unwrap()
        else {
            panic!("not a local command");
        };
        self.repository.as_ref().unwrap().run(&args).unwrap()
    }

    fn slot(&self, path: &str) -> PathBuf {
        self.root.join("slot").join(path)
    }
}

fn ok(output: AgentGitOutput) -> String {
    assert_eq!(output.exit_code, 0, "{}", output.output);
    output.output
}

fn picked(method: LandingMethod) {
    let mut fixture = Fixture::new();
    let (landed, head) = fixture.landed(method);
    let project_refs = |fixture: &Fixture| fixture.at("project", &["for-each-ref"]);
    let repository = fixture.start();
    let landing = repository.landing(&landed, &head).unwrap().unwrap();
    assert_eq!(landing.method, method);
    assert_eq!(repository.pull_request_head(7).unwrap(), Some(head));
    let before = project_refs(&fixture);

    ok(fixture.agent(&["switch", "-c", "pick", "origin/main"]));
    let mut pick = vec!["cherry-pick".to_owned()];
    if method == LandingMethod::Merge {
        pick.extend(["-m".into(), "1".into()]);
    } else {
        assert_eq!(
            landing.commits.len(),
            if method == LandingMethod::Rebase {
                2
            } else {
                1
            }
        );
    }
    pick.extend(landing.commits.iter().map(|id| id.as_hex().to_owned()));
    ok(fixture.agent(&pick.iter().map(String::as_str).collect::<Vec<_>>()));

    let repository = fixture.repository.as_ref().unwrap();
    let branch = repository.branch(50).unwrap();
    assert!(!branch.picking);
    assert_eq!(branch.commits.len(), landing.commits.len());
    assert_eq!(branch.commits[0], branch.head);
    // The change and nothing of what else is on develop.
    assert_eq!(
        std::fs::read_to_string(fixture.slot("a.txt")).unwrap(),
        "one\n2\n3\n4\n5\n"
    );
    assert!(fixture.slot("new.txt").exists() && !fixture.slot("other.txt").exists());
    let log = ok(fixture.agent(&["log", "-1", "--format=%an|%cn|%ce|%b"]));
    assert!(log.contains(&format!("|{}|{}|", IDENTITY.0, IDENTITY.1)));
    if method != LandingMethod::Squash && method != LandingMethod::Merge {
        assert!(log.starts_with("Dana|"), "{log}");
    }
    assert!(
        log.contains(&format!(
            "(cherry picked from commit {}",
            landing.commits.last().unwrap().as_hex()
        )),
        "{log}"
    );

    let remote = fixture.root.join("remote.git");
    let target = PushTarget::local_for_tests(&remote, "termloop/workflow-1").unwrap();
    assert_eq!(
        repository.push_new_branch(&branch.head, &target).unwrap(),
        PushOutcome::Pushed
    );
    // Never a second time, and never over somebody else's.
    let main = PushTarget::local_for_tests(&remote, "main").unwrap();
    for target in [&target, &main] {
        let older = &branch.commits[branch.commits.len() - 1];
        let again = repository.push_new_branch(older, target).unwrap();
        if older != &branch.head || std::ptr::eq(target, &main) {
            assert_eq!(again, PushOutcome::Moved);
        }
    }
    assert_eq!(
        fixture.id("remote.git", "refs/heads/termloop/workflow-1"),
        branch.head
    );
    assert_ne!(fixture.id("remote.git", "refs/heads/main"), branch.head);
    // The Project itself saw nothing of it.
    assert_eq!(project_refs(&fixture), before);
    assert!(!fixture.root.join("ran").exists());
}

#[test]
fn a_change_that_was_squashed_is_picked_to_another_branch() {
    picked(LandingMethod::Squash);
}

#[test]
fn a_change_that_was_merged_is_picked_to_another_branch() {
    picked(LandingMethod::Merge);
}

#[test]
fn a_change_that_was_rebased_is_picked_to_another_branch() {
    picked(LandingMethod::Rebase);
}

#[test]
fn a_conflict_is_resolved_or_leaves_nothing_behind() {
    let mut fixture = Fixture::new();
    let (landed, _) = fixture.landed(LandingMethod::Squash);
    fixture.at("work", &["checkout", "--quiet", "main"]);
    fixture.record("a.txt", "eins\n2\n3\n4\n5\n", "Say it in German");
    fixture.publish();
    fixture.start();
    ok(fixture.agent(&["switch", "-c", "pick", "origin/main"]));
    let conflict = fixture.agent(&["cherry-pick", landed.as_hex()]);
    assert_eq!(conflict.exit_code, 1);
    assert!(
        conflict.output.contains("CONFLICT") && conflict.output.contains("a.txt"),
        "{}",
        conflict.output
    );
    let private = fixture.root.to_str().unwrap().to_owned();
    assert!(!conflict.output.contains(&private), "{}", conflict.output);
    assert!(
        fixture
            .repository
            .as_ref()
            .unwrap()
            .branch(50)
            .unwrap()
            .picking
    );
    ok(fixture.agent(&["cherry-pick", "--abort"]));
    let branch = fixture.repository.as_ref().unwrap().branch(50).unwrap();
    assert!(!branch.picking && branch.commits.is_empty());
    assert_eq!(ok(fixture.agent(&["status", "--short"])), "");

    fixture.agent(&["cherry-pick", landed.as_hex()]);
    std::fs::write(fixture.slot("a.txt"), "one\n2\n3\n4\n5\n").unwrap();
    ok(fixture.agent(&["add", "a.txt"]));
    ok(fixture.agent(&["cherry-pick", "--continue"]));
    let log = ok(fixture.agent(&["log", "-1", "--format=%B"]));
    assert!(log.contains("(cherry picked from commit "), "{log}");
    let branch = fixture.repository.as_ref().unwrap().branch(50).unwrap();
    assert!(!branch.picking);
    assert_eq!(branch.commits.len(), 1);
}

#[test]
fn a_symlink_is_a_plain_file_and_attributes_run_nothing() {
    let mut fixture = Fixture::new();
    let outside = fixture.root.join("outside.txt");
    std::fs::write(&outside, "secret").unwrap();
    termloop_platform::test_support::create_directory_symlink(
        &outside,
        &fixture.root.join("work/link.txt"),
    )
    .unwrap();
    fixture.at("work", &["checkout", "--quiet", "develop"]);
    fixture.record(
        ".gitattributes",
        "*.txt filter=evil diff=evil merge=evil\n",
        "Attributes",
    );
    fixture.at("work", &["branch", "feature"]);
    fixture.publish_pull_request(7);
    fixture.publish();
    fixture.start();
    {
        let link = fixture.slot("link.txt");
        assert!(link.symlink_metadata().unwrap().is_file());
        // Written over, it still is a link in the commit, not outside.
        std::fs::write(&link, "elsewhere").unwrap();
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "secret");
    }
    // The checkout's next user finds it as if nobody had been there.
    let base = fixture.id("slot", "HEAD");
    let common = fixture.root.join("project/.git");
    fixture
        .runner
        .reset_detached_worktree(&fixture.root.join("slot"), &common, &base)
        .unwrap();
    assert!(!fixture.slot("link.txt").exists());
    assert_eq!(fixture.at("slot", &["status", "--porcelain"]), "");
    let start = fixture.id("remote.git", "develop");
    fixture
        .repository
        .as_ref()
        .unwrap()
        .start_at(&start)
        .unwrap();

    std::fs::write(fixture.slot("b.txt"), "changed\n").unwrap();
    assert!(ok(fixture.agent(&["diff", "b.txt"])).contains("+changed"));
    ok(fixture.agent(&["commit", "-a", "-m", "Change"]));
    let repository = fixture.repository.as_ref().unwrap();
    let branch = repository.branch(50).unwrap();
    let known = [
        repository.followed_tip("develop").unwrap().unwrap(),
        repository.followed_tip("main").unwrap().unwrap(),
    ];
    let unlike = repository.paths_unlike(&branch.head, &known).unwrap();
    assert!(unlike.contains(&"b.txt".to_owned()));
    // Already on a followed branch as it is.
    assert!(!unlike.contains(&".gitattributes".to_owned()));
}

#[test]
fn long_output_is_cut_and_a_source_never_prints_its_secret() {
    let mut fixture = Fixture::new();
    fixture.at("work", &["checkout", "--quiet", "develop"]);
    fixture.record("long.txt", &"line of text\n".repeat(20_000), "Long");
    fixture.at("work", &["branch", "feature"]);
    fixture.publish_pull_request(7);
    fixture.publish();
    fixture.start();
    let shown = fixture.agent(&["show", "HEAD:long.txt"]);
    assert!(shown.truncated && shown.output.len() <= OUTPUT_MAX_BYTES);

    let source =
        FetchSource::github("acme", "widgets", SecureSecret::new(SECRET.into()).unwrap()).unwrap();
    assert!(!format!("{source:?}").contains(SECRET));
    assert!(
        FetchSource::github("acme", "../x", SecureSecret::new(SECRET.into()).unwrap()).is_err()
    );
}
