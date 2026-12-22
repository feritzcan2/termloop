use std::cell::RefCell;
use std::path::PathBuf;

use termloop_gitio::{GitRunner, ObjectId, test_support};

use super::*;

/// A workspace as a test describes it, answered in the scripts' own format.
#[derive(Default)]
struct FakeFiles {
    before: Vec<String>,
    after: Vec<String>,
    new_folders: Vec<&'static str>,
    contents: HashMap<String, Vec<u8>>,
    sizes: HashMap<String, u64>,
    raw: Option<Vec<u8>>,
    read: RefCell<Vec<String>>,
    left_out: RefCell<Vec<String>>,
}

impl FakeFiles {
    fn line(kind: &str, content: &[u8], path: &str) -> String {
        format!("{kind} {}  ./{path}", hex(&Sha256::digest(content)))
    }

    fn modified(mut self, path: &str, content: &[u8]) -> Self {
        self.before.push(Self::line("f", b"before", path));
        self.added_as("f", path, content)
    }

    fn added(self, path: &str, content: &[u8]) -> Self {
        self.added_as("f", path, content)
    }

    fn added_as(mut self, kind: &str, path: &str, content: &[u8]) -> Self {
        self.after.push(Self::line(kind, content, path));
        self.contents.insert(path.into(), content.to_vec());
        self
    }

    fn deleted(mut self, path: &str) -> Self {
        self.before.push(Self::line("f", b"before", path));
        self
    }

    fn special(mut self, path: &str) -> Self {
        self.after.push(format!("o -  ./{path}"));
        self
    }
}

impl ChangeSource for FakeFiles {
    fn new_folders(&self) -> Result<Vec<u8>, ChangeReadFailure> {
        Ok(self
            .new_folders
            .iter()
            .map(|folder| format!("./{folder}\n"))
            .collect::<String>()
            .into_bytes())
    }

    fn differences(&self, left_out: &[String]) -> Result<Vec<u8>, ChangeReadFailure> {
        self.left_out.borrow_mut().extend_from_slice(left_out);
        if let Some(raw) = &self.raw {
            return Ok(raw.clone());
        }
        let mut lines = self.before.clone();
        lines.extend(self.after.iter().map(|line| format!("\t{line}")));
        Ok((lines.join("\n") + "\n").into_bytes())
    }

    fn sizes(&self, files: &[String]) -> Result<Vec<u8>, ChangeReadFailure> {
        Ok(files
            .iter()
            .map(|file| {
                let path = file.strip_prefix("./").unwrap();
                let size = self
                    .sizes
                    .get(path)
                    .copied()
                    .unwrap_or_else(|| self.contents[path].len() as u64);
                format!("  {size}\n")
            })
            .collect::<String>()
            .into_bytes())
    }

    fn read(&self, file: &str, max_bytes: usize) -> Result<Vec<u8>, ChangeReadFailure> {
        let path = file.strip_prefix("./").unwrap();
        self.read.borrow_mut().push(path.into());
        let content = self.contents[path].clone();
        if content.len() > max_bytes {
            return Err(ChangeReadFailure::TooLong);
        }
        Ok(content)
    }
}

struct Fixture {
    root: PathBuf,
    runner: GitRunner,
    head: ObjectId,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "termloop-change-{}",
            termloop_platform::generate_opaque_id()
        ));
        let project = root.join("project");
        std::fs::create_dir_all(project.join("app/src")).unwrap();
        let runner = GitRunner::discover().unwrap();
        test_support::initialize_repository(&runner, &project).unwrap();
        for (path, content) in [
            ("app/src/main.txt", "before"),
            ("README.md", "before"),
            (".gitignore", "node_modules/\n*.log\n"),
            (".gitattributes", "*.bin filter=lfs\n"),
            ("asset.bin", "before"),
        ] {
            std::fs::write(project.join(path), content).unwrap();
        }
        termloop_platform::test_support::create_directory_symlink(
            std::path::Path::new("app"),
            &project.join("link"),
        )
        .unwrap();
        test_support::commit_all(&runner, &project, "base").unwrap();
        let termloop_gitio::HeadState::Attached { oid, .. } =
            runner.inspect_repository(&project).unwrap().head
        else {
            panic!("a branch");
        };
        Self {
            root,
            runner,
            head: oid,
        }
    }

    fn collect_in(
        &self,
        folder: &str,
        workspace: &FakeFiles,
    ) -> Result<CollectedChange, ChangeRefusal> {
        let directory = self.root.join(termloop_platform::generate_opaque_id());
        std::fs::create_dir(&directory).unwrap();
        let repository = self
            .runner
            .prepare_repository(&directory, &self.root.join("project/.git"), &self.head)
            .unwrap();
        collect_changes(
            workspace,
            &repository,
            &ChangeLimits {
                folder,
                protected_paths: &termloop_domain::PROTECTED_PATHS_DEFAULT.map(str::to_owned),
            },
        )
    }

    /// The refusal, having made sure that no content was read before it.
    fn refused(&self, workspace: FakeFiles) -> String {
        let refusal = self.collect_in("", &workspace).unwrap_err().0;
        assert!(workspace.read.borrow().is_empty(), "{refusal}");
        refusal
    }
}

#[test]
fn a_plain_change_is_taken_whole_and_leftovers_of_a_build_are_not() {
    let fixture = Fixture::new();
    let workspace = FakeFiles {
        new_folders: vec!["node_modules", "new", "odd[1]"],
        ..FakeFiles::default()
    }
    .modified("app/src/main.txt", b"after\0\xff")
    .added("new/a.txt", b"new")
    .added_as("x", "run.sh", b"#!/bin/sh")
    .added("debug.log", b"noise")
    .deleted("README.md");
    let collected = fixture.collect_in("", &workspace).unwrap();
    assert_eq!(*workspace.left_out.borrow(), ["./node_modules"]);
    assert_eq!(collected.ignored, 2);
    let changes = collected
        .changes
        .into_iter()
        .map(|change| (change.path, change.content))
        .collect::<HashMap<_, _>>();
    assert_eq!(
        changes,
        HashMap::from([
            (
                "app/src/main.txt".to_owned(),
                Some((PreparedFileMode::Regular, b"after\0\xff".to_vec()))
            ),
            (
                "new/a.txt".into(),
                Some((PreparedFileMode::Regular, b"new".to_vec()))
            ),
            (
                "run.sh".into(),
                Some((PreparedFileMode::Executable, b"#!/bin/sh".to_vec()))
            ),
            ("README.md".into(), None),
        ])
    );
}

#[test]
fn a_project_below_the_repository_root_changes_only_its_own_folder() {
    let fixture = Fixture::new();
    let collected = fixture
        .collect_in(
            "app",
            &FakeFiles::default().modified("src/main.txt", b"after"),
        )
        .unwrap();
    assert_eq!(collected.changes[0].path, "app/src/main.txt");
    // Protection is decided by the path in the repository.
    let refusal = fixture
        .collect_in("app", &FakeFiles::default().added("Agents.md", b"obey"))
        .unwrap_err();
    assert!(refusal.0.contains("protects"));
}

#[test]
fn hostile_names_are_refused_before_anything_is_read() {
    let fixture = Fixture::new();
    for (path, reason) in [
        (".git/hooks/pre-commit", "Git's own files"),
        (".GIT/config", "Git's own files"),
        ("app/.git/config", "Git's own files"),
        ("app\\.git\\config", "Git's own files"),
        (".git ", "Git's own files"),
        ("../outside", "plain relative path"),
        ("app/../../outside", "plain relative path"),
        ("/etc/passwd", "plain relative path"),
        ("app//x", "plain relative path"),
        ("app/./x", "plain relative path"),
        ("trailing./x", "another system"),
        ("trailing ", "another system"),
        ("back\\slash", "another system"),
        ("a\u{202e}b", "another system"),
        (".github/workflows/ci.yml", "protects"),
        (".GitHub/workflows/ci.yml", "protects"),
        ("docs/claude.MD", "protects"),
        ("readme.md", "only in case"),
        ("APP/new.txt", "only in case"),
        ("README.md/x", "no folder"),
        ("link/x", "no folder"),
        ("app", "place of a folder"),
        ("more.bin", "another form"),
    ] {
        let refusal = fixture.refused(FakeFiles::default().added(path, b"x"));
        assert!(refusal.contains(reason), "{path:?}: {refusal}");
    }
    let long = "a/".repeat(300) + "b";
    assert!(
        fixture
            .refused(FakeFiles::default().added(&long, b"x"))
            .contains("permitted length")
    );
    // Protected paths may not be removed or changed either, and one refuses
    // everything around it.
    let refusal = fixture.refused(
        FakeFiles::default()
            .modified("app/src/main.txt", b"after")
            .deleted(".gitattributes"),
    );
    assert!(refusal.contains(".gitattributes") && !refusal.contains("main.txt"));
}

#[test]
fn anything_but_a_regular_file_refuses_the_whole_change() {
    let fixture = Fixture::new();
    let plain = || FakeFiles::default().modified("app/src/main.txt", b"after");
    // A new symlink, a file replaced by one, a changed and a removed one,
    // and a device or pipe.
    assert!(
        fixture
            .refused(plain().added_as("l", "new-link", b"/etc/passwd"))
            .contains("no regular file")
    );
    let mut replaced = plain().deleted("README.md");
    replaced
        .after
        .push(FakeFiles::line("l", b"/etc/passwd", "README.md"));
    assert!(fixture.refused(replaced).contains("no regular file"));
    let mut removed = plain();
    removed.before.push(FakeFiles::line("l", b"app", "link"));
    assert!(fixture.refused(removed).contains("no regular file"));
    let mut followed = plain().added("link", b"now a file");
    followed.before.push(FakeFiles::line("l", b"app", "link"));
    assert!(fixture.refused(followed).contains("no regular file"));
    assert!(
        fixture
            .refused(plain().special("pipe"))
            .contains("no regular file")
    );
}

#[test]
fn counts_and_sizes_are_bounded_before_and_while_reading() {
    let fixture = Fixture::new();
    let mut many = FakeFiles::default();
    for index in 0..=CHANGE_FILES_MAX {
        many = many.added(&format!("new-{index}"), b"x");
    }
    assert!(fixture.refused(many).contains("at most 100"));

    let mut large = FakeFiles::default().added("large", b"x");
    large
        .sizes
        .insert("large".into(), CHANGE_FILE_MAX_BYTES as u64 + 1);
    assert!(fixture.refused(large).contains("may have at most"));
    let mut together = FakeFiles::default();
    for index in 0..9 {
        let name = format!("part-{index}");
        together
            .sizes
            .insert(name.clone(), CHANGE_FILE_MAX_BYTES as u64);
        together = together.added(&name, b"x");
    }
    assert!(fixture.refused(together).contains("together"));

    // A container that lies about a size, or changes a file, gains nothing.
    let mut lying = FakeFiles::default().added("lying", &vec![b'x'; CHANGE_FILE_MAX_BYTES + 1]);
    lying.sizes.insert("lying".into(), 1);
    assert!(
        fixture
            .collect_in("", &lying)
            .unwrap_err()
            .0
            .contains("may have at most")
    );
    let mut swapped = FakeFiles::default().added("swapped", b"x");
    swapped.contents.insert("swapped".into(), b"y".to_vec());
    assert!(
        fixture
            .collect_in("", &swapped)
            .unwrap_err()
            .0
            .contains("changed while")
    );
}

#[test]
fn an_answer_in_another_form_is_never_guessed_at() {
    let fixture = Fixture::new();
    let digest = hex(&Sha256::digest(b"x"));
    for raw in [
        format!("\tf {digest}  ./a\n\tpart of a name\n"),
        format!("\tf \\{digest}  ./a\\\\nb\n"),
        format!("\tf {digest}  /etc/passwd\n"),
        format!("\tz {digest}  ./a\n"),
        "\tf abc  ./a\n".into(),
        format!("\tf {digest}  ./a\n\tx {digest}  ./a\n"),
    ] {
        let workspace = FakeFiles {
            raw: Some(raw.clone().into_bytes()),
            ..FakeFiles::default()
        };
        assert!(fixture.refused(workspace).contains("plain text"), "{raw:?}");
    }
    let binary = FakeFiles {
        raw: Some(format!("\tf {digest}  ./a\u{0}").into_bytes()),
        ..FakeFiles::default()
    };
    assert!(fixture.collect_in("", &binary).is_err());
    let not_text = FakeFiles {
        raw: Some([format!("\tf {digest}  ./a").as_bytes(), b"\xff\n"].concat()),
        ..FakeFiles::default()
    };
    assert!(fixture.refused(not_text).contains("plain text"));
    assert!(
        fixture
            .refused(FakeFiles::default())
            .contains("nothing to submit")
    );
    // What the listing says and the commit does not have never fits.
    assert!(
        fixture
            .refused(FakeFiles::default().modified("unknown.txt", b"x"))
            .contains("does not fit")
    );
    assert!(
        fixture
            .refused(FakeFiles::default().added("README.md", b"x"))
            .contains("does not fit")
    );
}

#[test]
fn a_refusal_names_a_bounded_quoted_part_of_the_paths() {
    let mut workspace = FakeFiles::default();
    for index in 0..20 {
        workspace = workspace.added(
            &format!(".github/{index}\u{202e}\"{}", "x".repeat(200)),
            b"x",
        );
    }
    let refusal = Fixture::new().refused(workspace);
    assert!(refusal.contains("and 15 more"));
    assert!(refusal.len() < termloop_domain::FIXER_REASON_MAX_BYTES);
    assert!(!refusal.contains('\u{202e}'));
}
