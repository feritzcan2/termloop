//! Commands that were killed for want of memory.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// What the engine answers for each try of a command, and whether anything
/// changed before the next one.
fn engine(codes: &'static [i32], unchanged: &'static str) -> Arc<FakeCli> {
    let tries = Arc::new(AtomicUsize::new(0));
    FakeCli::new(move |call| {
        let all = call.join(" ");
        if is_command(call) {
            let code = codes[tries.fetch_add(1, Ordering::SeqCst)];
            return exited(code, if code == 137 { "Killed" } else { "all good" });
        }
        let last = tries.load(Ordering::SeqCst).saturating_sub(1);
        let was_killed = codes[last] == 137;
        match () {
            () if all.contains("OOMKilled") => exited(0, "true\n"),
            () if all.contains("processes before <\"$1\"") => {
                exited(0, if was_killed { "0 1\n" } else { "1 1\n" })
            }
            () if all.contains("echo same") => exited(0, unchanged),
            () if call[0] == "inspect" => exited(0, "true\n"),
            () => exited(0, ""),
        }
    })
}

struct Run {
    _folders: Folders,
    runtime: Arc<ContainerRuntime>,
    container: Arc<RunContainer>,
    cli: Arc<FakeCli>,
}

fn run(codes: &'static [i32], unchanged: &'static str) -> Run {
    let folders = Folders::new();
    let cli = engine(codes, unchanged);
    let runtime = runtime(&folders, cli.clone());
    let started = runtime.start(&request(&folders, environment())).unwrap();
    Run {
        _folders: folders,
        runtime,
        container: started.container,
        cli,
    }
}

impl Run {
    fn command(&self, command: &str) -> RunCommandOutput {
        self.container
            .run_command(command, None, CommandUser::Own)
            .unwrap()
    }

    fn tries(&self) -> usize {
        let calls = self.cli.calls_of("exec");
        calls.iter().filter(|call| is_command(call)).count()
    }

    fn lost_something(&self) -> Option<bool> {
        self.runtime.measured("check-1").unwrap().killed_for_memory
    }
}

#[test]
fn one_that_changed_nothing_is_done_again_by_the_server() {
    let run = run(&[137, 0], "same\n");
    let answer = run.command("npm test");
    assert_eq!(answer.exit_code, Some(0));
    // Only the second result, and one line about the first.
    assert!(!answer.output.contains("Killed"));
    let lines = answer.output.lines().collect::<Vec<_>>();
    assert!(lines.len() == 2 && lines[0].contains("once more") && lines[1] == "all good");
    assert_eq!(answer.commands_left, RUN_COMMANDS_MAX - 1);
    assert_eq!(run.tries(), 2);
    // Nothing was lost in the end, so nobody hears of a small engine.
    assert_eq!(run.lost_something(), Some(false));
    run.container.remove();
    let measure = run.runtime.take_measured("check-1").unwrap();
    assert_eq!(measure.killed_for_memory, Some(false));
    let killed = measure.commands.iter().map(|one| one.killed_for_memory);
    assert_eq!(killed.collect::<Vec<_>>(), [true, false]);
}

#[test]
fn one_that_is_killed_alone_as_well_does_not_fit() {
    let run = run(&[137, 137, 1], "same\n");
    let answer = run.command("npm test");
    assert_eq!((answer.exit_code, run.tries()), (Some(137), 2));
    assert!(answer.output.contains("although no other command"));
    assert_eq!(run.lost_something(), Some(true));
    // A plain failure after it is none of memory.
    let plain = run.command("npm run lint");
    assert_eq!(
        (plain.exit_code, plain.output.as_str()),
        (Some(1), "all good")
    );
    assert_eq!(run.tries(), 3);
    assert_eq!(run.lost_something(), Some(true));
}

#[test]
fn one_that_may_have_changed_something_is_left_to_its_agent() {
    for (command, unchanged) in [
        // It wrote a file, or it could not be told.
        ("make", ""),
        // Whoever it speaks to would hear it twice.
        ("curl -d x https://acme.example", "same\n"),
    ] {
        let run = run(&[137, 0], unchanged);
        let answer = run.command(command);
        assert_eq!((answer.exit_code, run.tries()), (Some(137), 1), "{command}");
        assert!(answer.output.contains("exactly the same command again"));
        assert_eq!(run.lost_something(), Some(true));
        assert!(run.runtime.measured("check-1").unwrap().to_try_alone);
        // It has the memory to itself then, so there is no third time.
        let again = run.command(command);
        assert_eq!(
            (again.exit_code, again.output.as_str()),
            (Some(0), "all good")
        );
        assert_eq!(run.lost_something(), Some(false));
    }

    let run = run(&[137, 137], "");
    run.command("make");
    let again = run.command("make");
    assert!(again.output.contains("the same command will fail again"));
    // Whoever begins anew leaves that behind.
    assert!(run.runtime.take_to_try_alone("check-1"));
    assert!(!run.runtime.take_to_try_alone("check-1"));
    assert_eq!(run.lost_something(), None);
}

/// `cargo test -p termloop-teams-containers --lib a_real_engine_gives_a_killed -- --ignored
/// --nocapture`
#[test]
#[ignore = "needs a Docker engine with debian:13"]
fn a_real_engine_gives_a_killed_command_a_second_try() {
    struct Removed(Arc<RunContainer>);
    impl Drop for Removed {
        fn drop(&mut self) {
            assert!(self.0.remove());
        }
    }
    let folders = Folders::new();
    let runtime = real_runtime(&folders);
    let mut environment = environment();
    environment.image = "debian:13".into();
    environment.memory_mb = 256;
    environment.workspace_storage = Some(termloop_domain::RunWorkspaceStorage::Disk);
    let request = request(&folders, environment);
    let run = Removed(runtime.start(&request).unwrap().container);
    let command = |text: &str| {
        let answer = run
            .0
            .run_command(text, Some(120), CommandUser::Own)
            .unwrap();
        println!("{text}: {answer:?}");
        (answer.exit_code, answer.output)
    };
    let again = "exactly the same command again";
    let too_big = "although no other command";

    let plain = command("exit 3");
    assert_eq!(plain, (Some(3), String::new()));
    // It needs more than there is, and leaves nothing behind.
    let hungry = "perl -e '$x = q(a) x 900_000_000; print length $x'";
    let (code, said) = command(hungry);
    assert!(code == Some(137) && said.contains(too_big), "{said}");
    assert_eq!(command("exit 3").1, "");
    // The same after it wrote a file, deleted one, or left a program behind.
    std::thread::sleep(Duration::from_millis(50));
    for change in [
        "echo a > a",
        "rm a",
        "sleep 300 > /dev/null 2>&1 & echo $! > pid",
    ] {
        let (code, said) = command(&format!("{change}\n{hungry}"));
        assert!(code == Some(137) && said.contains(again), "{said}");
    }
    // It ended a program that ran before it.
    let (_, said) = command(&format!("kill -9 $(cat pid)\n{hungry}"));
    assert!(said.contains(again), "{said}");
    assert_eq!(command("echo fine").1, "fine\n");
}
