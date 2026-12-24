use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::super::images::EngineKind;
use super::*;
use crate::runtime::playbook_evaluation::run_commands::tests::configuration;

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
    }
}

fn try_now<'a>(gate: &'a MemoryGate, wanted: Wanted<'a>) -> Result<Pass<'a>, NoRoom> {
    gate.enter(wanted, NOW_OR_NEVER, &|| false, &|| ())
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
    // Nothing is known: half of what the run may use.
    assert_eq!(expected("make"), 2_048);
    for peak in [1_000, 2_000] {
        gate.learn_run(&run_record(&acme, peak, false));
    }
    let set_up = ContainerRunRecord {
        kind: ContainerRunKind::SetUp,
        ..run_record(&acme, 4_000, true)
    };
    gate.learn_run(&set_up);
    assert_eq!((expected("make"), gate.measured(&acme)), (2_048, None));
    gate.learn_run(&run_record(&acme, 1_500, false));
    assert_eq!(expected("make"), 2_600);
    assert_eq!(gate.measured(&acme), Some((2_000, 3)));

    // The same command, in this Project only.
    let pass = try_now(&gate, wanted(&acme, "a", "make lint")).unwrap();
    uses(&gate, &[("a", 300), ("b", 9_000)]);
    uses(&gate, &[("a", 200)]);
    assert_eq!(pass.end(false), Some(300));
    assert_eq!(expected("make lint"), 390);
    assert_eq!(expected("make"), 2_600);
    let shop = limited("shop", 4_096);
    let elsewhere = try_now(&gate, wanted(&shop, "a", "make lint")).unwrap();
    assert_eq!(elsewhere.expected_mb, 2_048);
    drop(elsewhere);
    // Never more than the run may use.
    let pass = try_now(&gate, wanted(&acme, "a", "make all")).unwrap();
    uses(&gate, &[("a", 4_000)]);
    pass.end(false);
    assert_eq!(expected("make all"), 4_096);
    // Over before anybody looked.
    assert_eq!(
        try_now(&gate, wanted(&acme, "a", "ls")).unwrap().end(false),
        None
    );
    assert_eq!(expected("ls"), EXPECTED_MIN_MB);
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
    assert_eq!(expected("another"), 4_096);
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
    assert_eq!(expected("make"), 2_048);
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
    assert_eq!((expected("make test"), expected("")), (2_048, 2_048));
}

#[test]
fn a_command_starts_only_beside_what_leaves_it_room() {
    let gate = gate(4_096);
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
    let state = |waited_for: Duration| {
        let mut state = gate.state();
        state.running.insert(
            "a".into(),
            Running {
                expected_mb: 2_048,
                seen_mb: None,
            },
        );
        state.waiting = [(1, "big", 3_000), (2, "small", 200)]
            .map(|(ticket, container, needs_mb)| Waiting {
                ticket,
                container: container.into(),
                needs_mb,
                since: Instant::now().checked_sub(waited_for).unwrap(),
            })
            .into();
        state
    };
    let now = state(Duration::ZERO);
    assert!(!now.may_start(1) && now.may_start(2));
    drop(now);
    let later = state(MAY_BE_PASSED_FOR);
    assert!(!later.may_start(1) && !later.may_start(2));
    drop(later);
    // Nothing runs any more: the first one, and only then the next.
    let mut free = state(MAY_BE_PASSED_FOR);
    free.running.clear();
    assert!(free.may_start(1) && !free.may_start(2));
}

#[test]
fn one_in_line_starts_when_there_is_room_and_leaves_with_its_run() {
    let gate = gate(4_096);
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
