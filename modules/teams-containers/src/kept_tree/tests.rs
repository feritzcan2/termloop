use std::path::Path;

use super::*;
use crate::cache_layer::{MEASURE_LAYERED, MEASURE_ON_TREE};
use crate::disk::MEASURE;
use crate::tests::{FakeCli, Folders, environment, exited, request, runtime};
use crate::{COPY, EXECUTE, KILL_ALL};

const TREE: &str = "termloop-run-7-tree";

/// Runs what a container would, with folders of its own for each path.
fn on_this_computer(root: &Path, script: &str) -> Result<String, String> {
    // It would end everything of whoever runs the tests.
    assert!(!script.contains("kill"));
    let place = |name: &str| root.join(name).to_str().unwrap().to_owned();
    for folder in ["home", "tmp", "bin", "workspace"] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
    }
    let script = script
        .replace("/workspace", &place("workspace"))
        .replace("/termloop-git", &place("git"))
        .replace("/source", &place("source"));
    let answer = std::process::Command::new("/bin/sh")
        .args(["-c", &script])
        .current_dir(root)
        .env("HOME", place("home"))
        .env("TMPDIR", place("tmp"))
        .env("PATH", format!("{}:/usr/bin:/bin:/sbin", place("bin")))
        .output()
        .unwrap();
    let said = |bytes| String::from_utf8(bytes).unwrap();
    if answer.status.success() {
        Ok(said(answer.stdout))
    } else {
        Err(said(answer.stderr))
    }
}

pub(super) fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(root: &Path, path: &str) -> Option<String> {
    std::fs::read_to_string(root.join(path)).ok()
}

fn modified(root: &Path, path: &str) -> std::time::SystemTime {
    let file = std::fs::metadata(root.join(path)).unwrap();
    file.modified().unwrap()
}

/// A tree that was built from a commit, and the checkout it came from.
fn kept() -> Folders {
    let folders = Folders::new();
    let root = &folders.0;
    for (path, text) in [
        ("source/app/main.cs", "main"),
        ("source/app/it's a name.cs", "odd"),
        ("source/gone/gone.cs", "gone"),
        ("source/build.sh", "exit 0"),
        ("source/yarn.lock", "1"),
        ("source/.gitignore", "bin/\n"),
    ] {
        write(root, path, text);
    }
    on_this_computer(
        root,
        "chmod +x /source/build.sh && ln -s main.cs /source/app/link.cs",
    )
    .unwrap();
    on_this_computer(root, COPY).unwrap();
    write(root, "workspace/app/bin/main.dll", "built");
    write(root, "workspace/gone/bin/gone.dll", "built");
    let kb = on_this_computer(root, KEEP).unwrap();
    assert!(kb.split_whitespace().next().unwrap().parse::<u64>().is_ok());
    folders
}

#[test]
fn only_what_differs_is_written_over_what_was_built() {
    let folders = kept();
    let root = &folders.0;
    let before = modified(root, "workspace/app/it's a name.cs");
    std::thread::sleep(Duration::from_millis(20));
    write(root, "source/app/main.cs", "changed");
    write(root, "source/app/new/new.cs", "new");
    std::fs::remove_dir_all(root.join("source/gone")).unwrap();
    on_this_computer(root, SYNC).unwrap();

    assert_eq!(read(root, "workspace/app/main.cs").unwrap(), "changed");
    assert_eq!(read(root, "workspace/app/link.cs").unwrap(), "changed");
    assert_eq!(read(root, "workspace/app/new/new.cs").unwrap(), "new");
    assert_eq!(read(root, "workspace/app/bin/main.dll").unwrap(), "built");
    assert_eq!(modified(root, "workspace/app/it's a name.cs"), before);
    assert!(modified(root, "workspace/app/main.cs") > before);
    // A project that is gone takes what was built of it along.
    assert!(!root.join("workspace/gone").exists());
    assert!(!root.join("workspace/.termloop-kept").exists());
    assert!(root.join("home/.profile").exists());
}

#[test]
fn a_file_that_can_be_run_or_becomes_a_link_differs() {
    let folders = kept();
    let root = &folders.0;
    on_this_computer(
        root,
        "chmod -x /source/build.sh && cd /source/app && rm main.cs && ln -s link.cs main.cs",
    )
    .unwrap();
    on_this_computer(root, SYNC).unwrap();
    on_this_computer(
        root,
        "[ ! -x /workspace/build.sh ] && [ -L /workspace/app/main.cs ]",
    )
    .unwrap();
}

#[test]
fn another_lock_or_toolchain_file_or_an_odd_name_ends_it() {
    for (path, text) in [
        ("source/yarn.lock", "2"),
        ("source/web/package-lock.json", "{}"),
        ("source/global.json", "{}"),
        ("source/app/two\nlines.cs", ""),
        ("source/app/back\\slash.cs", ""),
    ] {
        let folders = kept();
        write(&folders.0, path, text);
        assert!(on_this_computer(&folders.0, SYNC).is_err(), "{path}");
    }
    // Names that only look like one.
    let folders = kept();
    write(&folders.0, "source/app/Clock.cs", "");
    write(&folders.0, "source/app/block.rs", "");
    on_this_computer(&folders.0, SYNC).unwrap();
}

#[test]
fn a_tree_that_is_not_what_its_list_says_is_not_used() {
    let folders = kept();
    write(&folders.0, "workspace/app/main.cs", "other");
    assert!(on_this_computer(&folders.0, SYNC).is_err());
}

#[test]
fn a_build_that_changed_a_source_leaves_nothing_to_keep() {
    let folders = Folders::new();
    write(&folders.0, "source/main.cs", "main");
    on_this_computer(&folders.0, COPY).unwrap();
    write(&folders.0, "workspace/main.cs", "generated");
    assert!(on_this_computer(&folders.0, KEEP).is_err());
}

#[test]
fn a_file_git_would_show_goes_and_what_it_ignores_stays() {
    let folders = Folders::new();
    let root = &folders.0;
    write(root, "source/main.cs", "main");
    write(root, "source/.gitignore", "bin/\n");
    let git = crate::tests::git_copy::small_repository_of(&root.join("source"));
    std::fs::rename(git, root.join("git")).unwrap();
    on_this_computer(root, COPY).unwrap();
    write(root, "workspace/bin/main.dll", "built");
    write(root, "workspace/report.txt", "made");
    write(root, "workspace/tool/a note.txt", "made");
    on_this_computer(root, KEEP).unwrap();
    assert!(!root.join("workspace/report.txt").exists());
    assert!(!root.join("workspace/tool").exists());
    assert_eq!(read(root, "workspace/bin/main.dll").unwrap(), "built");
    assert_eq!(read(root, "workspace/main.cs").unwrap(), "main");
    assert!(!root.join("workspace/.git").exists());
    write(root, "workspace/report.txt", "made");
    assert!(on_this_computer(root, SYNC).is_err());
}

#[test]
fn what_go_built_is_kept_beside_the_sources() {
    let folders = Folders::new();
    let root = &folders.0;
    write(root, "source/go.mod", "module x");
    write(root, "home/.cache/go-build/aa", "built");
    write(
        root,
        "bin/go",
        "#!/bin/sh\n[ \"$1\" = env ] && echo \"$HOME/.cache/go-build\"\nexit 0\n",
    );
    let bin = root.join("bin/go");
    on_this_computer(root, &format!("chmod +x '{}'", bin.display())).unwrap();
    on_this_computer(root, COPY).unwrap();
    on_this_computer(root, KEEP).unwrap();
    std::fs::remove_dir_all(root.join("home")).unwrap();
    on_this_computer(root, SYNC).unwrap();
    assert_eq!(read(root, "home/.cache/go-build/aa").unwrap(), "built");
}

fn on_tree(folders: &Folders) -> RunContainerRequest {
    let mut environment = environment();
    environment.workspace_storage = Some(RunWorkspaceStorage::Disk);
    RunContainerRequest {
        tree: KeptTree::ReadOnly {
            volume: TREE.into(),
            build: "make".into(),
        },
        ..request(folders, environment)
    }
}

fn has(call: &[String], part: &str) -> bool {
    call.iter().any(|argument| argument == part)
}

/// An engine with a tree of `owner`'s that refuses each call `refuses` names.
fn engine(owner: String, refuses: fn(&[String]) -> bool) -> Arc<FakeCli> {
    FakeCli::new(move |call| {
        if refuses(call) {
            if has(call, EXECUTE) {
                return exited(1, "");
            }
            return Some(ContainerAnswer {
                code: Some(1),
                stderr: b"mount refused".to_vec(),
                ..Default::default()
            });
        }
        let measured = call
            .iter()
            .position(|part| part == MEASURE || part == MEASURE_LAYERED || part == MEASURE_ON_TREE);
        if let Some(at) = measured {
            return exited(0, &"1 /x\n".repeat(call.len() - at - 2));
        }
        if call[..2] == ["volume", "inspect"] {
            let volume = call.last().unwrap();
            let owner = if volume == TREE {
                format!("{owner}|")
            } else {
                String::new()
            };
            return exited(0, &format!("{owner}/engine/{volume}/_data\n"));
        }
        exited(
            0,
            if has(call, KEEP) {
                "2048\t/workspace\n"
            } else {
                ""
            },
        )
    })
}

fn user(folders: &Folders) -> String {
    run_user(&on_tree(folders), false)
}

#[test]
fn a_run_writes_only_into_a_layer_over_the_tree() {
    let folders = Folders::new();
    let cli = engine(user(&folders), |_| false);
    let started = runtime(&folders, cli.clone()).start(&on_tree(&folders));
    let container = started.unwrap().container;
    assert!(container.has_kept_tree());
    let name = container.name.clone();
    let calls = cli.calls.lock().unwrap().clone();
    let layer = calls.iter().find(|call| has(call, "type=overlay")).unwrap();
    let changes = format!("/engine/{name}-workspace/_data");
    assert!(has(
        layer,
        &format!("o=lowerdir=/engine/{TREE}/_data,upperdir={changes}/upper,workdir={changes}/work")
    ));
    let created = calls
        .iter()
        .find(|call| call[..2] == ["run", "--detach"])
        .unwrap();
    assert!(has(
        created,
        &format!("{name}-tree-layer:/workspace:rw,nocopy")
    ));
    assert!(has(created, &format!("{TREE}:/kept-tree:ro,nocopy")));
    assert!(!has(
        created,
        &format!("{name}-workspace:/workspace:rw,nocopy")
    ));
    assert!(calls.iter().any(|call| has(call, SYNC)));
    assert!(!calls.iter().any(|call| has(call, COPY)));
    // Only what it changed counts.
    let measured = calls
        .iter()
        .find(|call| has(call, MEASURE_ON_TREE))
        .unwrap();
    assert!(has(measured, CHANGED_FILES) && !has(measured, "/workspace"));

    assert!(container.remove());
    let removed = cli.calls_of("volume");
    let gone = |volume: &str| {
        removed
            .iter()
            .position(|call| call[1] == "rm" && call.last().unwrap() == volume)
    };
    let layer = gone(&format!("{name}-tree-layer")).unwrap();
    assert!(layer < gone(&format!("{name}-workspace")).unwrap());
    assert_eq!(gone(TREE), None);
}

#[test]
fn a_run_that_cannot_use_the_tree_copies_its_commit() {
    let refusals: [fn(&[String]) -> bool; 4] = [
        |call| has(call, "type=overlay"),
        |call| call.iter().any(|part| part.contains("-tree-layer:")),
        |call| has(call, SYNC),
        // The tree itself is gone.
        |call| call[..2] == ["volume", "inspect"] && has(call, TREE),
    ];
    for refuses in refusals {
        let folders = Folders::new();
        let cli = engine(user(&folders), refuses);
        let started = runtime(&folders, cli.clone()).start(&on_tree(&folders));
        let container = started.unwrap().container;
        assert!(!container.has_kept_tree());
        let calls = cli.calls.lock().unwrap().clone();
        assert!(calls.iter().any(|call| has(call, COPY)));
        let created = calls
            .iter()
            .rfind(|call| call[..2] == ["run", "--detach"])
            .unwrap();
        assert!(!created.iter().any(|part| part.contains(TREE)));
    }
    // Nor one whose files are somebody else's.
    let folders = Folders::new();
    let cli = engine("1:1".into(), |_| false);
    let started = runtime(&folders, cli).start(&on_tree(&folders));
    assert!(!started.unwrap().container.has_kept_tree());
}

fn building(folders: &Folders) -> RunContainerRequest {
    let mut request = on_tree(folders);
    request.tree = KeptTree::Fill(TREE.into());
    request.environment.setup_commands = vec!["restore".into(), "build".into()];
    request
}

#[test]
fn a_build_that_worked_is_kept_and_outlives_its_container() {
    let folders = Folders::new();
    let cli = engine(user(&folders), |_| false);
    let built = runtime(&folders, cli.clone()).build_tree(&building(&folders));
    assert_eq!((built.kept_mb, built.failure), (Some(2), None));
    let calls = cli.calls.lock().unwrap().clone();
    let made = calls
        .iter()
        .find(|call| call[..2] == ["volume", "create"] && has(call, TREE))
        .unwrap();
    assert!(has(made, "dev.termloop.tree=project-1"));
    assert!(
        !made
            .iter()
            .any(|part| part.starts_with("dev.termloop.run="))
    );
    let at = |script: &str| calls.iter().position(|call| has(call, script)).unwrap();
    // It gives way to every run.
    let created = calls
        .iter()
        .find(|call| call[..2] == ["run", "--detach"])
        .unwrap();
    assert!(has(created, "--oom-score-adj=1000") && has(created, "--cpu-shares=64"));
    assert!(has(created, NO_COMMIT_IN_VERSIONS));
    assert!(at(COPY) < at(KILL_ALL) && at(KILL_ALL) < at(KEEP));
    assert!(
        !calls
            .iter()
            .any(|call| call[..2] == ["volume", "rm"] && has(call, TREE))
    );
}

#[test]
fn a_build_that_failed_is_not_kept() {
    let folders = Folders::new();
    let cli = engine(user(&folders), |call| has(call, "restore"));
    let built = runtime(&folders, cli.clone()).build_tree(&building(&folders));
    assert_eq!(built.kept_mb, None);
    let outcomes = built.commands.iter().map(|command| &command.outcome);
    assert_eq!(
        outcomes.collect::<Vec<_>>(),
        [
            &PlaybookEvaluatorSetupOutcome::Exited(1),
            &PlaybookEvaluatorSetupOutcome::NotRun
        ]
    );
    assert!(!cli.calls.lock().unwrap().iter().any(|call| has(call, KEEP)));
}

#[test]
fn a_run_builds_its_own_sources_before_its_agent_begins() {
    let folders = Folders::new();
    let cli = engine(user(&folders), |_| false);
    let mut request = on_tree(&folders);
    request.environment.setup_commands = vec!["restore".into()];
    let run = runtime(&folders, cli).start(&request).unwrap();
    let ran = run.setup.iter().map(|command| command.command.as_str());
    assert_eq!(ran.collect::<Vec<_>>(), ["restore", "make"]);
}

#[test]
fn a_kept_build_and_a_run_on_it_have_no_commit_in_versions_and_others_do() {
    for (refuses, expected) in [(false, vec![true]), (true, vec![true, false])] {
        let folders = Folders::new();
        let cli = engine(
            user(&folders),
            if refuses {
                |call| has(call, SYNC)
            } else {
                |_| false
            },
        );
        runtime(&folders, cli.clone())
            .start(&on_tree(&folders))
            .unwrap();
        let calls = cli.calls_of("run");
        let created = calls.iter().filter(|call| has(call, "--detach"));
        let without = created.map(|call| has(call, NO_COMMIT_IN_VERSIONS));
        assert_eq!(without.collect::<Vec<_>>(), expected);
    }
}

#[test]
fn a_build_that_fails_over_the_tree_begins_from_nothing_untold() {
    // Whether the build fails, or already what comes before it.
    for fails in ["restore", "make"] {
        let folders = Folders::new();
        let refuses: fn(&[String]) -> bool = if fails == "make" {
            |call| has(call, "make")
        } else {
            |call| has(call, "restore")
        };
        let cli = engine(user(&folders), refuses);
        let mut request = on_tree(&folders);
        request.environment.setup_commands = vec!["restore".into()];
        let run = runtime(&folders, cli.clone()).start(&request).unwrap();
        assert!(!run.container.has_kept_tree());
        // Its agent sees what it would have seen without a tree.
        let ran = run.setup.iter().map(|command| command.command.as_str());
        assert_eq!(ran.collect::<Vec<_>>(), ["restore"]);
        // It has no more time than any run.
        let total = run.container.environment().total_seconds;
        assert!(total <= request.environment.total_seconds);
        let calls = cli.calls.lock().unwrap().clone();
        let layer = calls
            .iter()
            .position(|call| call[1] == "rm" && call.last().unwrap().ends_with("-tree-layer"))
            .unwrap();
        let copied = calls.iter().position(|call| has(call, COPY)).unwrap();
        assert!(layer < copied);
    }
}
