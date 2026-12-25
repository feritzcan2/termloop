//! A layer over the shared cache instead of a copy of it.

use std::sync::atomic::{AtomicUsize, Ordering};

use termloop_domain::RunWorkspaceStorage;
use termloop_invocation::PlaybookEvaluatorRunCache;

use super::super::arguments::prepare_arguments;
use super::super::cache::OPEN_CACHE;
use super::super::cache_layer::{LayerSupport, MEASURE_LAYERED, TRY_LAYER};
use super::super::disk::MEASURE;
use super::*;

const CACHE: &str = "termloop-run-7-cache";

fn copying(folders: &Folders) -> RunContainerRequest {
    let mut environment = environment();
    environment.workspace_storage = Some(RunWorkspaceStorage::Disk);
    environment.cache_copy = Some(true);
    RunContainerRequest {
        cache: RunCacheMount::ReadOnly(CACHE.into()),
        ..request(folders, environment)
    }
}

fn user(folders: &Folders) -> String {
    container_user(termloop_platform::path_owner(&folders.source()), false)
}

fn has(call: &[String], part: &str) -> bool {
    call.iter().any(|argument| argument == part)
}

/// An engine that keeps its volumes in `root`, with a cache of `owner`'s.
/// `other` may answer first.
fn engine(
    owner: String,
    root: &'static str,
    other: impl Fn(&[String]) -> Option<ContainerAnswer> + Send + Sync + 'static,
) -> Arc<FakeCli> {
    FakeCli::new(move |call| {
        if let Some(answer) = other(call) {
            return Some(answer);
        }
        let measured = call
            .iter()
            .position(|part| part == MEASURE || part == MEASURE_LAYERED);
        if let Some(at) = measured {
            return exited(0, &"1 /x\n".repeat(call.len() - at - 2));
        }
        if call[..2] == ["volume", "inspect"] {
            let volume = call.last().unwrap();
            let labels = if volume == CACHE {
                format!("{owner}|")
            } else {
                String::new()
            };
            return exited(0, &format!("{labels}{root}/{volume}/_data\n"));
        }
        exited(0, "")
    })
}

fn is_layer_volume(call: &[String]) -> bool {
    call[0] == "volume" && call[1] == "create" && has(call, "type=overlay")
}

fn mounts_layer(call: &[String]) -> bool {
    call[..2] == ["run", "--detach"] && call.iter().any(|part| part.contains("-cache-layer:"))
}

#[test]
fn a_run_gets_a_layer_with_exactly_these_calls() {
    let folders = Folders::new();
    let request = copying(&folders);
    let cli = engine(user(&folders), "/engine/volumes", |_| None);
    let run = runtime(&folders, cli.clone()).start(&request).unwrap();
    let name = run.container.name.clone();
    let server = server_id(&folders);
    let calls = cli.calls.lock().unwrap().clone();
    assert_eq!(
        calls
            .iter()
            .skip(4)
            .map(|call| call[..2].join(" "))
            .collect::<Vec<_>>(),
        [
            "info --format",
            "volume inspect",
            "volume create",
            "volume create",
            "volume create",
            "volume inspect",
            "volume create",
            "run --rm",
            "run --detach",
            "exec --",
            "exec --",
            "exec --",
            "exec --",
        ]
    );
    assert_eq!(
        calls[5],
        [
            "volume",
            "inspect",
            "--format",
            r#"{{index .Labels "dev.termloop.cache-user"}}|{{.Mountpoint}}"#,
            "--",
            CACHE
        ]
    );
    let layer = format!("{name}-cache-layer");
    let changes = format!("{name}-cache-changes");
    let path = format!("/engine/volumes/{changes}/_data");
    assert_eq!(
        calls[10],
        [
            "volume",
            "create",
            "--driver",
            "local",
            "--label",
            &format!("dev.termloop.server={server}"),
            "--label",
            "dev.termloop.run=check-1",
            "--label",
            "dev.termloop.project=project-1",
            "--opt",
            "type=overlay",
            "--opt",
            "device=overlay",
            "--opt",
            &format!(
                "o=lowerdir={path}/check:/engine/volumes/{CACHE}/_data,upperdir={path}/upper,workdir={path}/work"
            ),
            "--",
            &layer,
        ]
    );
    // One short container readies the layer with the run's own volumes.
    assert_eq!(
        calls[11],
        prepare_arguments(
            &server,
            &name,
            &request,
            &[
                (format!("{name}-workspace"), "/workspace"),
                (format!("{name}-home"), "/home/termloop"),
                (changes.clone(), "/cache-layer"),
            ],
            false,
        )
    );
    // Two mounts are all that differs from a run that copies, and the shared
    // cache stays mounted, which is what keeps the engine from removing it.
    let mut created = calls[12].clone();
    assert!(has(&created, &format!("{CACHE}:/cache:ro,nocopy")));
    let at = created.iter().position(|part| part == "--").unwrap();
    assert_eq!(
        created.drain(at - 4..at).collect::<Vec<_>>(),
        [
            "--volume",
            &format!("{layer}:/home/termloop/cache:rw,nocopy"),
            "--volume",
            &format!("{changes}:/cache-layer:ro,nocopy"),
        ]
    );
    assert_eq!(
        created,
        create_arguments(
            ContainerProgram::Docker,
            &server,
            &name,
            &request,
            WayOut::Engine,
            false
        )
        .unwrap()
    );
    assert!(has(&calls[13], TRY_LAYER) && has(&calls[14], COPY));
    assert_eq!(
        calls[15][4..],
        [
            "-c",
            MEASURE_LAYERED,
            "termloop",
            "/workspace",
            "/home/termloop",
            "/cache-layer/upper"
        ]
    );
    assert_eq!(
        run.container.evaluator_context(&run.setup).cache,
        PlaybookEvaluatorRunCache::Copied
    );

    cli.calls.lock().unwrap().clear();
    assert!(run.container.remove());
    let removed = cli.calls_of("volume");
    assert_eq!(
        removed.iter().map(|call| &call[3]).collect::<Vec<_>>(),
        [
            &layer,
            &changes,
            &format!("{name}-workspace"),
            &format!("{name}-home")
        ]
    );
}

#[test]
fn an_engine_without_root_notes_deletions_in_its_own_way() {
    let folders = Folders::new();
    let cli = engine("0:0".into(), "/engine", |call| {
        (call[0] == "info")
            .then(|| exited(0, r#"["name=seccomp","name=rootless"]"#))
            .flatten()
    });
    runtime(&folders, cli.clone())
        .start(&copying(&folders))
        .unwrap();
    let calls = cli.calls_of("volume");
    let made = calls.iter().find(|call| is_layer_volume(call)).unwrap();
    assert!(made[made.len() - 3].ends_with("/work,userxattr"));
}

#[test]
fn a_run_copies_where_no_layer_can_be_right() {
    let folders = Folders::new();
    let copies = |program, request: RunContainerRequest, cli: Arc<FakeCli>| {
        let runtime = Arc::new(ContainerRuntime::with_cli(program, &folders.0, cli.clone()));
        runtime.start(&request).unwrap();
        assert!(
            !cli.calls_of("volume")
                .iter()
                .any(|call| has(call, "type=overlay"))
        );
        assert!(
            cli.calls_of("exec")
                .iter()
                .any(|call| has(call, COPY_CACHE))
        );
    };
    let mine = || user(&folders);
    // Another program, somebody else's files, a cache of an earlier version.
    copies(
        ContainerProgram::Podman,
        copying(&folders),
        engine(mine(), "/engine", |_| None),
    );
    for owner in ["4242:4242", ""] {
        copies(
            ContainerProgram::Docker,
            copying(&folders),
            engine(owner.into(), "/engine", |_| None),
        );
    }
    // A cache nobody warmed yet.
    let empty = RunContainerRequest {
        cache: RunCacheMount::Empty,
        ..copying(&folders)
    };
    copies(
        ContainerProgram::Docker,
        empty,
        engine(mine(), "/engine", |_| None),
    );
    // Paths that mean something in the options of a mount.
    for root in ["/a,b", "/a:b", "/a\\b", "/a b", "relative"] {
        copies(
            ContainerProgram::Docker,
            copying(&folders),
            engine(mine(), root, |_| None),
        );
    }
}

#[test]
fn a_refused_layer_is_replaced_by_a_copy_and_remembered() {
    type Refuses = fn(&[String]) -> bool;
    let cases: [(Refuses, &str, bool); 5] = [
        (is_layer_volume, "invalid option", true),
        (mounts_layer, "failed to mount local volume", true),
        (mounts_layer, "the engine is out of processes", false),
        (|call| has(call, TRY_LAYER), "Input/output error", true),
        (|call| has(call, TRY_LAYER), "No such container: x", false),
    ];
    for (refuses, said, remembered) in cases {
        let folders = Folders::new();
        let cli = engine(user(&folders), "/engine", move |call| {
            refuses(call).then(|| failed(said)).flatten()
        });
        let warned = Arc::new(Mutex::new(Vec::new()));
        let runtime = Arc::new(
            ContainerRuntime::with_cli(ContainerProgram::Docker, &folders.0, cli.clone())
                .with_warnings({
                    let warned = warned.clone();
                    move |line| warned.lock().unwrap().push(line.to_owned())
                }),
        );
        let run = runtime.start(&copying(&folders)).unwrap();
        let name = run.container.name.clone();
        let calls = cli.calls.lock().unwrap().clone();
        let last = |wanted: &dyn Fn(&[String]) -> bool| {
            calls.iter().rposition(|call| wanted(call)).unwrap()
        };
        // Everything of the first attempt goes before the second begins.
        let refused = last(&|call| refuses(call));
        let gone = last(&|call| has(call, "rm") && call.last().unwrap().ends_with("-home"));
        let copied = last(&|call| has(call, COPY_CACHE));
        assert!(refused < gone && gone < copied, "{said}");
        assert!(
            calls.contains(
                &["volume", "rm", "--", &format!("{name}-cache-layer")]
                    .map(str::to_owned)
                    .to_vec()
            )
        );
        // The run is measured and removed like any that copies.
        assert!(calls.iter().any(|call| has(call, MEASURE)), "{said}");
        cli.calls.lock().unwrap().clear();
        assert!(run.container.remove());
        assert_eq!(cli.calls_of("volume").len(), 2);

        assert_eq!(warned.lock().unwrap().len(), 1);
        assert!(warned.lock().unwrap()[0].contains(said));
        cli.calls.lock().unwrap().clear();
        runtime.start(&copying(&folders)).unwrap();
        let tried = cli
            .calls_of("volume")
            .iter()
            .any(|call| is_layer_volume(call));
        assert_eq!(tried, !remembered, "{said}");
        assert_eq!(warned.lock().unwrap().len(), if remembered { 1 } else { 2 });
    }
}

#[test]
fn an_engine_that_made_a_layer_is_asked_again_after_a_refusal() {
    let folders = Folders::new();
    let started = Arc::new(AtomicUsize::new(0));
    let cli = engine(user(&folders), "/engine", {
        let started = started.clone();
        move |call| {
            (mounts_layer(call) && started.fetch_add(1, Ordering::SeqCst) == 1)
                .then(|| failed("failed to mount local volume"))
                .flatten()
        }
    });
    let runtime = runtime(&folders, cli);
    for _ in 0..3 {
        runtime.start(&copying(&folders)).unwrap();
        assert_eq!(*lock(&runtime.layer_support), LayerSupport::Works);
    }
    assert_eq!(started.load(Ordering::SeqCst), 3);
}

#[test]
fn a_layer_without_an_answer_leaves_nothing() {
    let folders = Folders::new();
    let cli = engine(user(&folders), "/engine", |call| {
        mounts_layer(call).then(|| timed_out("")).flatten()
    });
    let runtime = runtime(&folders, cli.clone());
    assert_eq!(
        runtime.start(&copying(&folders)),
        Err(RunContainerFailure::CreateFailed)
    );
    let removed = cli
        .calls_of("volume")
        .into_iter()
        .filter(|call| call[1] == "rm")
        .count();
    assert_eq!((cli.calls_of("rm").len(), removed), (2, 4));
    assert_eq!(*lock(&runtime.layer_support), LayerSupport::Untried);
}

#[test]
fn a_layer_that_stays_keeps_what_it_is_made_of() {
    let folders = Folders::new();
    let cli = engine(user(&folders), "/engine", |call| {
        (call[..2] == ["volume", "rm"] && call[3].ends_with("-cache-layer"))
            .then(|| failed("volume is in use"))
            .flatten()
    });
    let run = runtime(&folders, cli.clone())
        .start(&copying(&folders))
        .unwrap();
    assert!(!run.container.remove());
    let removed = cli.calls_of("volume");
    assert!(
        !removed
            .iter()
            .any(|call| call[1] == "rm" && call[3].ends_with("-cache-changes"))
    );
}

#[test]
fn the_sweep_removes_a_layer_first() {
    let folders = Folders::new();
    started(&folders, environment(), FakeCli::new(|_| exited(0, "")));
    let listing = |stays: bool| {
        FakeCli::new(move |call| {
            if call[..2] == ["volume", "ls"] {
                exited(
                    0,
                    "termloop-run-1-cache-changes\ntermloop-run-1-cache-layer\ntermloop-run-1-home\n",
                )
            } else if stays && call[..2] == ["volume", "rm"] {
                failed("volume is in use")
            } else {
                exited(0, "")
            }
        })
    };
    let cli = listing(false);
    assert!(runtime(&folders, cli.clone()).sweep_orphans());
    let removed = |cli: &FakeCli| {
        let mut names = cli
            .calls_of("volume")
            .into_iter()
            .filter(|call| call[1] == "rm")
            .map(|call| call[3].clone())
            .collect::<Vec<_>>();
        names.dedup();
        names
    };
    assert_eq!(
        removed(&cli),
        [
            "termloop-run-1-cache-layer",
            "termloop-run-1-cache-changes",
            "termloop-run-1-home"
        ]
    );
    let cli = listing(true);
    assert!(!runtime(&folders, cli.clone()).sweep_orphans());
    assert_eq!(removed(&cli), ["termloop-run-1-cache-layer"]);
}

#[test]
fn a_cache_that_could_not_be_opened_is_none() {
    let folders = Folders::new();
    let mut request = copying(&folders);
    request.cache = RunCacheMount::Fill(CACHE.into());
    request.environment.cache_copy = None;
    request.environment.setup_commands = vec!["fill".into()];
    for (command, opened, expected) in [
        (0, 0, None),
        (0, 1, Some(RunContainerFailure::CreateFailed)),
        // The command's own failure is the reason then.
        (1, 1, None),
    ] {
        let cli = engine(user(&folders), "/engine", move |call| {
            if has(call, OPEN_CACHE) {
                return exited(opened, "");
            }
            is_command(call).then(|| exited(command, "")).flatten()
        });
        let warmed = runtime(&folders, cli.clone()).warm_up(&request, &[]);
        assert_eq!(warmed.failure, expected);
        let asked = cli
            .calls_of("exec")
            .iter()
            .any(|call| has(call, OPEN_CACHE));
        assert_eq!(asked, command == 0);
    }
}

/// `TERMLOOP_TEST_RUN_IMAGE=<present image> cargo test -p termloop-teams-containers --lib
/// a_real_engine_layers -- --ignored --nocapture`
#[test]
#[ignore = "needs a Docker engine with the alpine image or the one named"]
fn a_real_engine_layers_a_run_over_a_cache_it_cannot_change() {
    let folders = Folders::new();
    let runtime = real_runtime(&folders);
    let wanted = |commands: &[&str], cache| {
        let mut request = copying(&folders);
        request.run_id = "termloop-test-layer".into();
        request.environment = ProjectRunEnvironment {
            image: real_image(),
            // More than is written below: the kernel can kill what fills it with
            // a file.
            memory_mb: 2_048,
            disk_mb: Some(1_024),
            cpus: 2,
            command_timeout_seconds: 120,
            total_seconds: 600,
            setup_commands: commands.iter().map(ToString::to_string).collect(),
            ..request.environment
        };
        request.cache = cache;
        request
    };
    struct Volume(Arc<ContainerRuntime>, String);
    impl Drop for Volume {
        fn drop(&mut self) {
            assert!(self.0.remove_cache_volume(&self.1));
        }
    }
    struct Removed(Arc<RunContainer>);
    impl Drop for Removed {
        fn drop(&mut self) {
            assert!(self.0.remove());
        }
    }
    let output = |run: &Removed, command: &str| {
        let output = run.0.run_command(command, None, CommandUser::Own).unwrap();
        (output.exit_code, output.output.trim().to_owned())
    };
    let volumes = || {
        let listed = &["volume", "ls", "--quiet"];
        runtime
            .listed(listed, &server_id(&folders), LABEL_RUN)
            .unwrap()
    };
    const STATE: &str = "cd /cache && find . -exec stat -c '%n %a %u %s %Y' {} + | sort | sha256sum && find . -type f -exec sha256sum {} + | sort | sha256sum";

    let volume = Volume(runtime.clone(), runtime.cache_volume_name());
    // Many small files, some large, folders and files closed as cargo and Go
    // close them.
    let warmed = runtime.warm_up(&wanted(
        &[
            "for a in $(seq 200); do mkdir -p /cache/s/$a && (cd /cache/s/$a && seq 1000 | split -l 10 - f); done",
            "mkdir -p /cache/go/mod && echo one > /cache/go/mod/file && ln -s nowhere /cache/dangling && dd if=/dev/zero of=/cache/big bs=1M count=600 2>/dev/null && chmod -R a-w /cache/go",
        ],
        RunCacheMount::Fill(volume.1.clone()),
    ), &[]);
    assert!(warmed.failure.is_none(), "{:?}", warmed.commands);

    let start = || {
        let began = Instant::now();
        let request = wanted(&[], RunCacheMount::ReadOnly(volume.1.clone()));
        let run = Removed(runtime.start(&request).unwrap().container);
        (run, began.elapsed())
    };
    let (run, layered_in) = start();
    assert_eq!(*lock(&runtime.layer_support), LayerSupport::Works);
    assert_eq!(volumes().len(), 4);
    let before = output(&run, STATE);
    assert_eq!(before.0, Some(0));
    assert_eq!(
        output(&run, "ls -A ~/cache | tr '\\n' ' '").1,
        "big dangling go s"
    );
    for change in [
        "echo two >> ~/cache/go/mod/file && test \"$(cat ~/cache/go/mod/file | tr '\\n' ' ')\" = 'one two '",
        "rm -rf ~/cache/s/1 && mkdir ~/cache/s/1 && test -z \"$(ls -A ~/cache/s/1)\"",
        "chmod -R a-w ~/cache/s/2 && chmod -R u+w ~/cache/s/2 && rm -rf ~/cache/s/2",
        "mkdir ~/cache/new && mv ~/cache/new ~/cache/newer && mv ~/cache/s/3/faa ~/cache/newer/",
        "rm -rf ~/cache/go ~/cache/dangling",
    ] {
        let changed = output(&run, change);
        assert_eq!(changed.0, Some(0), "{change}: {}", changed.1);
    }
    for poison in [
        "echo bad > /cache/s/4/faa",
        "rm -rf /cache/s",
        "touch /cache-layer/upper/x",
        "touch /cache-layer/check/x",
        "mount -o remount,rw /cache",
    ] {
        assert_ne!(output(&run, poison).0, Some(0), "{poison}");
    }
    assert_eq!(output(&run, STATE), before);
    // The engine keeps the shared cache for as long as the run lasts.
    assert!(!runtime.remove_cache_volume(&volume.1));

    // Two runs do not see each other, and only what one wrote is measured:
    // the cache alone is 600 MB of the 1,024.
    let (other, _) = start();
    assert_eq!(output(&other, "cat ~/cache/go/mod/file").1, "one");
    let used = |run: &Removed| run.0.disk.as_ref().map(|disk| run.0.used_kb(disk).unwrap());
    assert!(used(&other).unwrap() < 10 * 1_024);
    // A folder closed in the layer hides nothing.
    assert_eq!(
        other.0.run_command(
            "mkdir -p ~/cache/shut/in && dd if=/dev/zero of=$HOME/cache/shut/in/big bs=1M count=1100; chmod 0 ~/cache/shut",
            None,
            CommandUser::Own,
        ),
        Err(RunCommandRefusal::DiskLimit)
    );
    assert_eq!(volumes().len(), 4);

    // A daemon that stopped leaves the layer to the next one's sweep.
    assert!(real_runtime(&folders).sweep_orphans());
    assert_eq!(volumes(), Vec::<String>::new());
    drop((run, other));

    // The same engine when it copies.
    *lock(&runtime.layer_support) = LayerSupport::Refused;
    let copied_in = {
        let mut request = wanted(&[], RunCacheMount::ReadOnly(volume.1.clone()));
        request.environment.disk_mb = Some(4_096);
        let began = Instant::now();
        let run = Removed(runtime.start(&request).unwrap().container);
        let took = began.elapsed();
        assert_eq!(output(&run, STATE), before);
        took
    };
    eprintln!("prepared with a layer in {layered_in:?}, with a copy in {copied_in:?}");
}
