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

fn write(root: &Path, path: &str, text: &str) {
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
fn a_file_git_would_show_is_neither_kept_nor_brought() {
    let folders = Folders::new();
    let root = &folders.0;
    write(root, "source/main.cs", "main");
    write(root, "source/.gitignore", "bin/\n");
    let git = crate::tests::git_copy::small_repository_of(&root.join("source"));
    std::fs::rename(git, root.join("git")).unwrap();
    on_this_computer(root, COPY).unwrap();
    write(root, "workspace/bin/main.dll", "built");
    write(root, "workspace/report.txt", "made");
    assert!(on_this_computer(root, KEEP).is_err());
    std::fs::remove_file(root.join("workspace/report.txt")).unwrap();
    on_this_computer(root, KEEP).unwrap();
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

/// Builds a made-up program with `make`, keeps that, and begins runs from it.
#[test]
#[ignore = "needs a Docker engine with the gcc of the image named in TERMLOOP_TEST_KEPT_IMAGE"]
fn a_real_engine_lets_runs_begin_from_a_kept_build() {
    let image = std::env::var("TERMLOOP_TEST_KEPT_IMAGE").unwrap();
    let folders = Folders::new();
    let root = &folders.0;
    write(
        root,
        "source/Makefile",
        "all: bin/a bin/b\nbin/%: %.c\n\tmkdir -p bin\n\tcc -o $@ $<\n\techo $< >> bin/made\n",
    );
    write(root, "source/.gitignore", "bin/\n");
    write(root, "source/a.c", "int main(void) { return 0; }\n");
    write(root, "source/b.c", "int main(void) { return 0; }\n");
    let git = crate::tests::git_copy::small_repository_of(&root.join("source"));
    std::fs::remove_dir_all(root.join("source/.git")).unwrap();
    let runtime = crate::tests::real_runtime(&folders);
    let mut request = on_tree(&folders);
    request.git = Some(git);
    request.environment.image = image;
    request.environment.memory_mb = 1_024;
    request.environment.disk_mb = Some(1_024);
    let volume = runtime.tree_volume_name();
    let mut building = request.clone();
    building.run_id = "kept-build".into();
    building.tree = KeptTree::Fill(volume.clone());
    building.environment.setup_commands = vec!["make".into()];
    let built = runtime.build_tree(&building);
    assert!(built.kept_mb.is_some(), "{:?}", built.commands);
    assert_eq!(runtime.kept_volumes(), Some(vec![volume.clone()]));

    request.tree = KeptTree::ReadOnly {
        volume: volume.clone(),
        build: "make".into(),
    };
    let says = |request: &RunContainerRequest, command: &str| {
        let run = runtime.start(request).unwrap();
        let ran = run
            .container
            .run_command(command, None, crate::CommandUser::Own);
        let has_tree = run.container.has_kept_tree();
        // The engine keeps the tree while a run is on it.
        assert!(!has_tree || !runtime.remove_cache_volume(&volume));
        assert!(run.container.remove());
        (has_tree, ran.unwrap().output.trim().to_owned())
    };
    let made = "sort bin/made | uniq -c | tr -s ' \\n' ' '; ls -a | grep -c termloop";
    // The kept build made each once; only what differs is made again.
    write(root, "source/b.c", "int main(void) { return 1; }\n");
    let (has_tree, said) = says(&request, &format!("{made}; bin/b; echo $?"));
    assert_eq!((has_tree, said.as_str()), (true, "1 a.c 2 b.c 0\n1"));
    // Nothing of that run is in the tree.
    write(root, "source/b.c", "int main(void) { return 0; }\n");
    let (has_tree, said) = says(&request, made);
    assert_eq!((has_tree, said.as_str()), (true, "1 a.c 1 b.c 0"));
    // Sources that do not build begin from nothing.
    write(root, "source/b.c", "no\n");
    let (has_tree, said) = says(&request, "ls bin 2> /dev/null | wc -l");
    assert_eq!((has_tree, said.as_str()), (false, "0"));
    assert!(runtime.remove_cache_volume(&volume));
}
