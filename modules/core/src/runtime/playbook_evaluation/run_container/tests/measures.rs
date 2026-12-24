use super::*;
use crate::runtime::playbook_evaluation::run_container::measures::RunMeasure;

const NOW: u64 = 1_000 * 60_000;

/// An engine whose `stats` say `usage` for each container of a run, beside a
/// container that is not this server's.
fn measured_engine(usage: &'static Mutex<&'static str>) -> Arc<FakeCli> {
    let names = Mutex::new(Vec::<String>::new());
    FakeCli::new(move |call| match call[0].as_str() {
        "run" => {
            let name = call.iter().position(|part| part == "--name").unwrap() + 1;
            names.lock().unwrap().push(call[name].clone());
            exited(0, "")
        }
        "stats" => {
            assert!(!call.iter().any(|part| part.starts_with("termloop-run-")));
            let usage = *usage.lock().unwrap();
            if usage.is_empty() {
                return None;
            }
            let names = names.lock().unwrap();
            let rows = names.iter().map(|name| format!("{name}\t{usage}\n"));
            exited(
                0,
                &format!("others\t9GiB / 9GiB\t900%\n{}", rows.collect::<String>()),
            )
        }
        "inspect" => exited(0, "true\n"),
        _ if is_command(call) => match call.last().unwrap().as_str() {
            "leak" => exited(0, "token ghp_abcdefghijklmnopqrstuvwxyz0123456789\n"),
            "long" => exited(1, &format!("{}the end", "x".repeat(9_000))),
            _ => timed_out("half"),
        },
        _ => exited(0, ""),
    })
}

#[test]
fn a_run_is_measured_from_outside_and_only_while_it_has_a_container() {
    static USAGE: Mutex<&str> = Mutex::new("1GiB / 4GiB\t50.00%");
    let folders = Folders::new();
    let cli = measured_engine(&USAGE);
    let runtime = runtime(&folders, cli.clone());
    assert!(runtime.sample_runs(Some(8_192), NOW).is_empty());
    assert!(cli.calls_of("stats").is_empty());

    let started = runtime.start(&request(&folders, environment())).unwrap();
    let points = runtime.sample_runs(Some(8_192), NOW);
    assert_eq!((points.len(), points[0].memory_used_mb), (1, 0));
    // A higher value of the same minute stands for it.
    *USAGE.lock().unwrap() = "2GiB / 4GiB\t150.00%";
    assert!(runtime.sample_runs(Some(8_192), NOW + 5_000).is_empty());
    // An odd answer, or none, changes nothing.
    for odd in ["-- / --\t--", ""] {
        *USAGE.lock().unwrap() = odd;
        assert!(runtime.sample_runs(Some(8_192), NOW + 60_000).is_empty());
    }
    *USAGE.lock().unwrap() = "1GiB / 4GiB\t100.00%";
    let points = runtime.sample_runs(Some(8_192), NOW + 65_000);
    assert_eq!(points.len(), 1);
    assert_eq!((points[0].memory_used_mb, points[0].run_count), (2_048, 1));

    let container = started.container;
    assert!(
        container
            .run_command("leak", None, CommandUser::Own)
            .is_ok()
    );
    assert!(
        container
            .run_command("long", None, CommandUser::Own)
            .is_ok()
    );
    assert!(
        container
            .run_command("slow", None, CommandUser::Own)
            .is_ok()
    );
    assert!(container.remove() && container.remove());
    // Once for the command that failed, and once before the container went.
    assert_eq!(cli.calls_of("inspect").len(), 2);
    assert!(measured(&runtime).commands[1].killed_for_memory);
    let points = runtime.sample_runs(Some(8_192), NOW + 70_000);
    assert_eq!(
        points
            .iter()
            .map(|point| point.memory_used_mb)
            .collect::<Vec<_>>(),
        [1_024, 0]
    );
    let asked = cli.calls_of("stats").len();
    assert!(runtime.sample_runs(Some(8_192), NOW + 75_000).is_empty());
    assert_eq!(cli.calls_of("stats").len(), asked);

    let measure = runtime.take_measured("check-1").unwrap();
    assert!(runtime.take_measured("check-1").is_none());
    assert_eq!((measure.samples, measure.memory_peak_mb), (3, 2_048));
    assert_eq!(measure.cpu_peak_percent, 150);
    assert_eq!(measure.cpu_average_percent(), Some(100));
    assert_eq!(measure.killed_for_memory, Some(true));
    let [leak, long, slow] = &measure.commands[..] else {
        panic!("three commands");
    };
    assert!(leak.withheld && leak.output_end.is_empty() && leak.command.is_empty());
    assert_eq!((long.exit_code, long.output_end.len()), (Some(1), 4_096));
    assert!(long.output_end.ends_with("the end"));
    assert!(slow.timed_out && slow.exit_code.is_none());
}

fn measured(runtime: &ContainerRuntime) -> RunMeasure {
    runtime.measured("check-1").unwrap()
}

#[test]
fn waiting_for_memory_costs_a_run_neither_time_nor_a_command() {
    static USAGE: Mutex<&str> = Mutex::new("");
    let folders = Folders::new();
    let runtime = runtime(&folders, measured_engine(&USAGE));
    let container = runtime
        .start(&request(&folders, environment()))
        .unwrap()
        .container;
    runtime.note_machine(Some(images::EngineMachine {
        kind: images::EngineKind::DockerDesktop,
        cpus: 2,
        memory_mb: 2_048,
        free_disk_mb: None,
    }));
    let other = environment();
    let enter = |command| {
        let wanted = Wanted {
            environment: &other,
            container: "another",
            command,
        };
        let patience = Patience {
            lasts: Duration::ZERO,
            gives_up: true,
        };
        runtime
            .gate
            .enter(wanted, patience, &|| false, &|| ())
            .unwrap()
    };
    let ends_at = container.ends_at_epoch_ms();
    let running = enter("one");
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| container.run_command("make", None, CommandUser::Own));
        while measured(&runtime).waiting_since_epoch_ms.is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(30));
        // Shown on time while it lasts.
        assert!(container.ends_at_epoch_ms() >= ends_at + 30);
        drop(running);
        assert!(waiting.join().unwrap().is_ok());
    });
    let measure = measured(&runtime);
    assert_eq!(measure.waiting_since_epoch_ms, None);
    assert!(measure.waited_ms >= 30);
    assert_eq!(measure.commands[0].waited_ms, measure.waited_ms);
    assert!(container.ends_at_epoch_ms() >= ends_at + measure.waited_ms);

    // What it ran so far was quick, so only a new command waits. This run
    // waited as long as it may: the agent hears so and can try again.
    lock(&container.state).waited = RUN_WAITS_MAX;
    let running = enter("two");
    let busy = container.run_command("make all", None, CommandUser::Own);
    assert_eq!(busy, Err(RunCommandRefusal::EngineBusy));
    drop(running);
    let again = container
        .run_command("make all", None, CommandUser::Own)
        .unwrap();
    assert_eq!(again.commands_left, RUN_COMMANDS_MAX - 2);

    // A run that ends takes its waiting command along.
    lock(&container.state).waited = Duration::ZERO;
    let running = enter("three");
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| container.run_command("make more", None, CommandUser::Own));
        while measured(&runtime).waiting_since_epoch_ms.is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        container.close();
        let gone = waiting.join().unwrap();
        assert_eq!(gone, Err(RunCommandRefusal::ContainerGone));
    });
    drop(running);
}

#[test]
fn a_proxy_counts_for_the_engine_but_not_for_the_run() {
    static USAGE: Mutex<&str> = Mutex::new("100MiB / 4GiB\t1.00%");
    let folders = Folders::new();
    let runtime = runtime(&folders, measured_engine(&USAGE));
    runtime
        .measures
        .begin("check-1", vec!["one".into(), "two".into()]);
    runtime.measures.begin("check-2", vec!["three".into()]);
    let cli = FakeCli::new(|_| exited(0, "one\t100MiB / 4GiB\t1.00%\ntwo\t20MiB / 256MiB\t1%\n"));
    let asking = ContainerRuntime {
        measures: runtime.measures.clone(),
        ..ContainerRuntime::with_cli(ContainerProgram::Podman, &folders.0, cli)
    };
    asking.sample_runs(None, NOW);
    let points = asking.sample_runs(None, NOW + 60_000);
    assert_eq!((points[0].memory_used_mb, points[0].run_count), (120, 1));
    assert_eq!(runtime.measured("check-1").unwrap().memory_peak_mb, 100);
    // One the engine did not list has no measures, and no zeros.
    assert_eq!(runtime.measured("check-2").unwrap().samples, 0);
}

#[test]
fn the_engine_says_where_it_runs_and_what_it_has() {
    use images::EngineKind;
    let folders = Folders::new();
    let here = folders.0.to_str().unwrap().to_owned();
    for (program, answer, expected) in [
        (
            ContainerProgram::Docker,
            "8\t8321499136\t/no/such\tDocker Desktop".to_owned(),
            Some((EngineKind::DockerDesktop, 7_936)),
        ),
        (
            ContainerProgram::Docker,
            "8\t8321499136\t/no/such\tUbuntu 24.04 LTS".to_owned(),
            Some((EngineKind::VirtualMachine, 7_936)),
        ),
        (
            ContainerProgram::Podman,
            "8\t8321499136\t/no/such\tfedora".to_owned(),
            Some((EngineKind::VirtualMachine, 7_936)),
        ),
        (
            ContainerProgram::Docker,
            format!("8\t8321499136\t{here}\tDebian"),
            Some((EngineKind::NativeLinux, 7_936)),
        ),
        (
            ContainerProgram::Docker,
            "8\t8321499136\t/no/such".to_owned(),
            Some((EngineKind::Unknown, 7_936)),
        ),
        (ContainerProgram::Docker, "0\t0\t\t".to_owned(), None),
        (ContainerProgram::Docker, "no idea".to_owned(), None),
        (ContainerProgram::Docker, String::new(), None),
    ] {
        let cli = FakeCli::new(move |_| exited(0, &answer));
        let machine = ContainerRuntime::with_cli(program, &folders.0, cli).machine();
        assert_eq!(
            machine.map(|machine| (machine.kind, machine.memory_mb)),
            expected
        );
    }
}
