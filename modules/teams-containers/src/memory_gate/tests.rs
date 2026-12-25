use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::super::images::EngineKind;
use super::*;
use crate::tests::configuration;

const NOW_OR_NEVER: Patience = Patience {
    lasts: Duration::ZERO,
    gives_up: true,
};

fn gate(memory_mb: u32) -> MemoryGate {
    let gate = MemoryGate::default();
    gate.note_machine(Some(EngineMachine {
        kind: EngineKind::DockerDesktop,
        cpus: 8,
        memory_mb,
        free_disk_mb: None,
    }));
    gate
}

fn limited(project: &str, memory_mb: u32) -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        memory_mb,
        ..configuration(project)
    }
}

fn wanted<'a>(
    environment: &'a ProjectRunEnvironment,
    container: &'a str,
    command: &'a str,
) -> Wanted<'a> {
    Wanted {
        environment,
        container,
        command,
        alone: false,
        is_background: false,
    }
}

fn try_now<'a>(gate: &'a MemoryGate, wanted: Wanted<'a>) -> Result<Pass<'a>, NoRoom> {
    gate.enter(wanted, NOW_OR_NEVER, &|| false, &|| ())
}

/// Every `make` of the Project is expected to need 2 GB.
fn makes_with_2_gb(gate: &MemoryGate) {
    let peak = Peak {
        mb: 1_575,
        is_lower_bound: false,
    };
    gate.state().learn_command("acme", "make", peak);
}

fn uses(gate: &MemoryGate, used: &[(&str, u32)]) {
    gate.note_use(
        used.iter()
            .map(|(name, mb)| ((*name).to_owned(), *mb))
            .collect(),
    );
}

fn run_record(environment: &ProjectRunEnvironment, peak: u32, killed: bool) -> ContainerRunRecord {
    serde_json::from_value(serde_json::json!({
        "id": "run", "kind": "run", "projectId": environment.project_id,
        "startedAtEpochMs": 1, "finishedAtEpochMs": 2,
        "image": environment.image, "memoryLimitMb": environment.memory_mb,
        "cpuLimit": 2, "diskLimitMb": 1024, "expectedMb": 1, "memoryPeakMb": peak,
        "killedForMemory": killed, "commandCount": 1, "failedCommandCount": 0,
    }))
    .unwrap()
}

#[test]
fn a_command_is_expected_to_need_what_it_used_before() {
    let gate = gate(8_192);
    let acme = limited("acme", 4_096);
    let expected = |command: &str| {
        try_now(&gate, wanted(&acme, "a", command))
            .unwrap()
            .expected_mb
    };
    // No measurements yet.
    assert_eq!(expected("make"), START_MB);
    assert_eq!(gate.expected_of_project(&acme), 2_048);
    for peak in [1_000, 2_000] {
        gate.learn_run(&run_record(&acme, peak, false));
    }
    let set_up = ContainerRunRecord {
        kind: ContainerRunKind::SetUp,
        ..run_record(&acme, 4_000, true)
    };
    gate.learn_run(&set_up);
    assert_eq!(gate.expected_of_project(&acme), 2_048);
    assert_eq!(gate.measured(&acme), None);
    gate.learn_run(&run_record(&acme, 1_500, false));
    assert_eq!(gate.expected_of_project(&acme), 2_600);
    assert_eq!(expected("make"), 2_600);
    assert_eq!(expected("cat a | head"), EXPECTED_MIN_MB);
    assert_eq!(gate.measured(&acme), Some((2_000, 3)));

    // The same command, in this Project only.
    let pass = try_now(&gate, wanted(&acme, "a", "make lint")).unwrap();
    uses(&gate, &[("a", 300), ("b", 9_000)]);
    uses(&gate, &[("a", 200)]);
    assert_eq!(pass.end(false).peak_mb, Some(300));
    assert_eq!(expected("make lint"), 390);
    let shop = limited("shop", 4_096);
    let elsewhere = try_now(&gate, wanted(&shop, "a", "make lint")).unwrap();
    assert_eq!(elsewhere.expected_mb, START_MB);
    drop(elsewhere);
    // Never more than the run may use.
    let pass = try_now(&gate, wanted(&acme, "a", "make all")).unwrap();
    uses(&gate, &[("a", 4_000)]);
    pass.end(false);
    assert_eq!(expected("make all"), 4_096);
    // Over before anybody looked.
    assert_eq!(
        try_now(&gate, wanted(&acme, "a", "ls"))
            .unwrap()
            .end(false)
            .peak_mb,
        None
    );
    assert_eq!(expected("ls"), EXPECTED_MIN_MB);
}

#[test]
fn new_builds_queue_by_project_and_image_while_reads_can_pass() {
    let gate = gate(4_096);
    let acme = limited("acme", 4_096);
    for _ in 0..MEASURED_RUNS_MIN {
        gate.learn_run(&run_record(&acme, 2_000, false));
    }
    let first = try_now(&gate, wanted(&acme, "a", "make test")).unwrap();
    assert_eq!(first.expected_mb, 2_600);
    assert_eq!(
        try_now(&gate, wanted(&acme, "b", "make all")).err(),
        Some(NoRoom::Busy)
    );
    assert!(try_now(&gate, wanted(&acme, "b", "cat README")).is_ok());
    let other = ProjectRunEnvironment {
        image: "other".into(),
        ..acme.clone()
    };
    assert_eq!(
        try_now(&gate, wanted(&other, "b", "make all"))
            .unwrap()
            .expected_mb,
        START_MB
    );
    drop(first);
    assert!(try_now(&gate, wanted(&acme, "b", "make all")).is_ok());
}

#[test]
fn a_killed_command_raises_what_is_expected() {
    let gate = gate(8_192);
    let acme = limited("acme", 4_096);
    let expected = |command: &str| {
        try_now(&gate, wanted(&acme, "a", command))
            .unwrap()
            .expected_mb
    };
    let pass = try_now(&gate, wanted(&acme, "a", "make")).unwrap();
    uses(&gate, &[("a", 1_000)]);
    // 1.3 times what it had when it was killed would kill it again.
    pass.end(true);
    assert_eq!(expected("make"), 4_096);
    // Killed between two looks.
    try_now(&gate, wanted(&acme, "a", "quick"))
        .unwrap()
        .end(true);
    assert_eq!(expected("quick"), 4_096);
    gate.learn_run(&run_record(&acme, 1_000, true));
    assert_eq!(gate.expected_of_project(&acme), 4_096);
    assert_eq!(gate.measured(&acme), None);
}

#[test]
fn light_runs_say_nothing_about_a_new_command() {
    let gate = gate(8_192);
    let acme = limited("acme", 4_096);
    for _ in 0..MEASURED_RUNS_MIN {
        gate.learn_run(&run_record(&acme, 2, false));
    }
    let expected = |command: &str| {
        try_now(&gate, wanted(&acme, "a", command))
            .unwrap()
            .expected_mb
    };
    assert_eq!(expected("make"), START_MB);
    assert_eq!(expected("cat a b | head"), EXPECTED_MIN_MB);

    // One that was killed by what others used, and ends when it is alone.
    let ends_with = |peak, killed| {
        let pass = try_now(&gate, wanted(&acme, "a", "make")).unwrap();
        uses(&gate, &[("a", peak)]);
        pass.end(killed);
    };
    ends_with(500, true);
    assert_eq!(expected("make"), 4_096);
    ends_with(2_000, false);
    assert_eq!(expected("make"), 2_600);
    ends_with(2_100, true);
    assert_eq!(expected("make"), 4_096);
}

#[test]
fn what_an_earlier_server_kept_counts() {
    let gate = gate(8_192);
    let acme = limited("acme", 4_096);
    let record = |command: &str, peak: Option<u32>, withheld| ContainerCommandRecord {
        run_id: "run".into(),
        project_id: "acme".into(),
        started_at_epoch_ms: 1,
        duration_ms: 1,
        command: command.into(),
        exit_code: Some(0),
        timed_out: false,
        output_end: String::new(),
        withheld,
        waited_ms: 0,
        expected_mb: 1,
        memory_peak_mb: peak,
        killed_for_memory: false,
    };
    gate.learn_commands(&[
        record("make", Some(1_000), false),
        record("make test", None, false),
        record("", Some(9), true),
    ]);
    let expected = |command: &str| {
        try_now(&gate, wanted(&acme, "a", command))
            .unwrap()
            .expected_mb
    };
    assert_eq!(expected("make"), 1_300);
    assert_eq!((expected("make test"), expected("")), (START_MB, START_MB));
}

#[test]
fn a_command_starts_only_beside_what_leaves_it_room() {
    let gate = gate(4_096);
    makes_with_2_gb(&gate);
    let acme = limited("acme", 4_096);
    let try_in = |container| try_now(&gate, wanted(&acme, container, "make"));
    // Alone it always starts, even when others at rest leave too little.
    uses(&gate, &[("others", 3_000)]);
    let first = try_in("a").unwrap();
    assert_eq!(try_in("b").err(), Some(NoRoom::Busy));
    // 2 GB run, half of one is the reserve, so just under 1.5 GB are left.
    uses(&gate, &[]);
    assert!(try_in("b").is_err());
    drop(first);
    let first = try_in("a").unwrap();
    gate.note_machine(gate.machine().map(|machine| EngineMachine {
        memory_mb: 4_608,
        ..machine
    }));
    // What rests elsewhere counts, its own container does not.
    uses(&gate, &[("a", 100), ("b", 400), ("others", 1)]);
    assert!(try_in("b").is_err());
    uses(&gate, &[("a", 100), ("b", 400)]);
    let second = try_in("b").unwrap();
    // One that takes more than was expected leaves less.
    uses(&gate, &[("a", 3_000), ("b", 100)]);
    drop(second);
    assert!(try_in("b").is_err());
    drop(first);
    assert!(try_in("b").is_ok());
    assert!(gate.state().running.is_empty() && gate.state().waiting.is_empty());

    // An engine that never said what it has holds nobody up.
    let unknown = MemoryGate::default();
    let _first = try_now(&unknown, wanted(&acme, "a", "make")).unwrap();
    assert!(try_now(&unknown, wanted(&acme, "b", "make")).is_ok());
    unknown.note_machine(gate.machine());
    unknown.note_machine(None);
    assert_eq!(unknown.machine(), gate.machine());
}

#[test]
fn one_that_fits_passes_another_only_for_a_while() {
    let gate = gate(4_096);
    let state = |waited_for: Duration, in_use: u32| {
        let mut state = gate.state();
        state.running.insert(
            "a".into(),
            Running {
                is_background: false,
                expected_mb: 2_048,
                seen_mb: None,
                now_mb: in_use,
                is_alone: false,
                had_company: false,
            },
        );
        state.waiting = [(1, "big", 3_000), (2, "small", 200)]
            .map(|(ticket, container, needs_mb)| Waiting {
                is_background: false,
                wants_all: false,
                ticket,
                container: container.into(),
                needs_mb,
                since: Instant::now().checked_sub(waited_for).unwrap(),
            })
            .into();
        state
    };
    let now = state(Duration::ZERO, 1_000);
    assert!(!now.may_start(1) && now.may_start(2));
    drop(now);
    let later = state(MAY_BE_PASSED_FOR, 3_500);
    assert!(!later.may_start(1) && !later.may_start(2));
    drop(later);
    // From then on only what is really in use keeps it waiting.
    assert!(state(MAY_BE_PASSED_FOR, 3_456).may_start(1));
    // Nothing runs any more: the first one, and only then the next.
    let mut free = state(MAY_BE_PASSED_FOR, 3_500);
    free.running.clear();
    assert!(free.may_start(1) && !free.may_start(2));
}

#[test]
fn one_in_line_starts_when_there_is_room_and_leaves_with_its_run() {
    let gate = gate(4_096);
    makes_with_2_gb(&gate);
    let acme = limited("acme", 4_096);
    let patient = Patience {
        lasts: Duration::from_secs(60),
        gives_up: true,
    };
    let told = AtomicUsize::new(0);
    let over = AtomicBool::new(false);
    let first = try_now(&gate, wanted(&acme, "a", "make")).unwrap();
    std::thread::scope(|scope| {
        let enter = |container| {
            gate.enter(
                wanted(&acme, container, "make"),
                patient,
                &|| over.load(Ordering::SeqCst),
                &|| {
                    told.fetch_add(1, Ordering::SeqCst);
                },
            )
            .map(|pass| pass.expected_mb)
        };
        let waits_for = |count| {
            while told.load(Ordering::SeqCst) < count {
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let second = scope.spawn(move || enter("b"));
        waits_for(1);
        drop(first);
        assert_eq!(second.join().unwrap(), Ok(2_048));

        let first = try_now(&gate, wanted(&acme, "a", "make")).unwrap();
        let cancelled = scope.spawn(move || enter("b"));
        waits_for(2);
        over.store(true, Ordering::SeqCst);
        assert_eq!(cancelled.join().unwrap(), Err(NoRoom::Over));
        drop(first);
    });
    assert!(gate.state().running.is_empty() && gate.state().waiting.is_empty());

    // One that may not give up starts when its patience is over.
    let _first = try_now(&gate, wanted(&acme, "a", "make")).unwrap();
    let insists = Patience {
        gives_up: false,
        ..NOW_OR_NEVER
    };
    assert!(
        gate.enter(wanted(&acme, "b", "make"), insists, &|| false, &|| ())
            .is_ok()
    );
}

#[test]
fn a_new_project_is_guessed_and_never_by_the_limit() {
    let expected = |engine_mb: u32, guess: Option<u32>, limit_mb: u32| {
        let gate = gate(engine_mb);
        gate.note_guess("acme", guess);
        gate.expected_of_project(&limited("acme", limit_mb))
    };
    // Whatever the limit is, half of the guess.
    assert_eq!(expected(16_384, Some(4_096), 15_616), 2_048);
    assert_eq!(expected(16_384, Some(4_096), 6_000), 2_048);
    assert_eq!(expected(16_384, Some(1_024), 15_616), 512);
    assert_eq!(expected(16_384, None, 15_616), UNKNOWN_MB);
    // What a large one needs still leaves room for two others.
    assert_eq!(expected(7_936, Some(12_288), 7_168), 1_984);
    assert_eq!(expected(7_936, Some(12_288), 1_000), 1_000);
}

#[test]
fn an_unknown_command_waits_only_while_the_memory_is_in_use() {
    let gate = gate(7_936);
    // Its runs take nearly all there is.
    gate.note_guess("acme", Some(8_192));
    let acme = limited("acme", 7_168);
    let run = |container, command| try_now(&gate, wanted(&acme, container, command));
    let _tests = run("a", "make test").unwrap();
    uses(&gate, &[("a", 2_500), ("a-docker", 1_100)]);
    let build = run("b", "make").unwrap();
    uses(&gate, &[("a", 2_500), ("a-docker", 1_100), ("b", 3_400)]);
    assert_eq!(run("c", "make").err(), Some(NoRoom::Busy));
    // What only looks still gets through.
    assert!(run("c", "env | sort").is_ok());
    // It took much, but no longer does.
    uses(&gate, &[("a", 2_500), ("a-docker", 1_100), ("b", 300)]);
    assert!(run("c", "make").is_ok());
    drop(build);
}

#[test]
fn a_killed_command_has_the_memory_to_itself_until_it_ends() {
    let gate = gate(16_384);
    let acme = limited("acme", 15_616);
    let run = |container, command| try_now(&gate, wanted(&acme, container, command));
    let first = run("a", "make").unwrap();
    let beside = run("b", "make lint").unwrap();
    uses(&gate, &[("a", 1_000)]);
    let seen = first.end(true);
    assert_eq!(seen.peak_mb, Some(1_000));
    assert!(!seen.was_alone && !seen.was_kept_alone);
    assert_eq!(run("a", "make").err(), Some(NoRoom::Busy));
    beside.end(false);
    let again = run("a", "make").unwrap();
    assert_eq!(run("b", "make docs").err(), Some(NoRoom::Busy));
    // What takes next to nothing is no company, and keeps nobody waiting.
    assert!(run("b", "ls").is_ok());
    let seen = again.end(false);
    assert!(seen.was_alone && seen.was_kept_alone);
    // It ended, so it is a command like any other.
    let again = run("a", "make").unwrap();
    assert!(!again.end(false).was_kept_alone);

    // One that is asked for alone, of which nothing is known.
    let only = Wanted {
        alone: true,
        ..wanted(&acme, "a", "make lint")
    };
    let other = run("b", "make all").unwrap();
    assert_eq!(try_now(&gate, only).err(), Some(NoRoom::Busy));
    drop(other);
    let _light = run("b", "ls").unwrap();
    let kept = try_now(&gate, only).unwrap();
    assert!(run("c", "make all").is_err());
    drop(kept);
    assert!(run("c", "make all").is_ok());
}

#[test]
fn background_work_waits_for_all_and_keeps_nobody_waiting() {
    let gate = gate(8_192);
    let environment = limited("acme", 7_168);
    let background = Wanted {
        is_background: true,
        ..wanted(&environment, "background", "make tree")
    };
    let run = try_now(&gate, wanted(&environment, "run", "make")).unwrap();
    assert!(try_now(&gate, background).is_err());
    run.end(false);

    let build = try_now(&gate, background).unwrap();
    uses(&gate, &[("background", 7_000)]);
    // Neither one that needs much nor one that wants all waits for it.
    makes_with_2_gb(&gate);
    let make = try_now(&gate, wanted(&environment, "run", "make")).unwrap();
    make.end(false);
    let alone = Wanted {
        alone: true,
        ..wanted(&environment, "run", "make")
    };
    try_now(&gate, alone).unwrap().end(false);
    // Killed as it gave way, it still never takes all for itself.
    build.end(true);
    let again = try_now(&gate, background).unwrap();
    assert!(!again.end(false).was_kept_alone);
    // Nor does that make a run's own command wait for the others.
    try_now(&gate, background).unwrap().end(true);
    let make = try_now(&gate, wanted(&environment, "run", "make tree")).unwrap();
    assert!(!make.end(false).was_kept_alone);
}
