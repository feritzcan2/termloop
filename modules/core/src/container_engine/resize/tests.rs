use std::sync::{Arc, Mutex};

use super::*;
use crate::ContainerProgram;
use crate::runtime::playbook_evaluation::run_container::ContainerAnswer;
use crate::runtime::playbook_evaluation::run_container::tests::{FakeCli, exited};

const HAD: u32 = 4_096;
const WANTED: u32 = 5_120;

/// Docker Desktop as far as it is needed: it reads its settings when it starts.
struct Desktop {
    settings: PathBuf,
    runs: bool,
    others: Vec<&'static str>,
    version: &'static str,
    /// Which starts bring nothing up, counted from the first.
    broken_starts: Vec<usize>,
    starts: usize,
    is_missing: bool,
    stops_fail: bool,
    /// What it takes instead of the settings, for a value that has no effect.
    stubborn_mb: Option<u32>,
}

impl Desktop {
    fn memory_mb(&self) -> u32 {
        self.stubborn_mb.unwrap_or_else(|| {
            let text = std::fs::read_to_string(&self.settings).unwrap();
            let fields = serde_json::from_str::<Value>(&text).unwrap();
            fields["MemoryMiB"].as_u64().unwrap() as u32
        })
    }

    fn answer(&mut self, call: &[String]) -> Option<ContainerAnswer> {
        if self.is_missing {
            return None;
        }
        match (call[0].as_str(), call.get(1).map(String::as_str)) {
            ("version", _) => exited(0, self.version),
            ("desktop", Some("status")) => exited(0, "running"),
            ("desktop", Some("stop")) => {
                if self.stops_fail {
                    return None;
                }
                self.runs = false;
                exited(0, "")
            }
            ("desktop", Some("start")) => {
                self.starts += 1;
                self.runs = !self.broken_starts.contains(&self.starts);
                exited(if self.runs { 0 } else { 1 }, "")
            }
            ("info", _) if self.runs => {
                // A little less than it was given, as a virtual machine shows.
                let bytes = u64::from(self.memory_mb() - 150) << 20;
                exited(0, &format!("4\t{bytes}\t/nowhere\tDocker Desktop\n"))
            }
            ("ps", _) if self.runs => {
                let rows = self.others.iter().map(|name| format!("{name}\t\n"));
                exited(0, &rows.collect::<String>())
            }
            _ => exited(1, ""),
        }
    }
}

struct Case {
    root: PathBuf,
    desktop: Arc<Mutex<Desktop>>,
    cli: Arc<FakeCli>,
    containers: ContainerRuntime,
    resize: EngineResize,
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Case {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "termloop-engine-resize-{}",
            termloop_platform::generate_opaque_id()
        ));
        std::fs::create_dir_all(root.join("docker")).unwrap();
        std::fs::create_dir_all(root.join("state")).unwrap();
        let settings = root.join("docker/settings-store.json");
        std::fs::write(&settings, Self::text(HAD)).unwrap();
        let desktop = Arc::new(Mutex::new(Desktop {
            settings,
            runs: true,
            others: vec![],
            version: "Docker Desktop 4.40.0 (187762)\n",
            broken_starts: vec![],
            starts: 0,
            is_missing: false,
            stops_fail: false,
            stubborn_mb: None,
        }));
        let answering = desktop.clone();
        let cli = FakeCli::new(move |call| answering.lock().unwrap().answer(call));
        let state = root.join("state");
        let containers = ContainerRuntime::with_cli(ContainerProgram::Docker, &state, cli.clone());
        let resize = Self::opened(&root);
        Self {
            root,
            desktop,
            cli,
            containers,
            resize,
        }
    }

    fn opened(root: &Path) -> EngineResize {
        let settings = Some(root.join("docker/settings-store.json"));
        EngineResize {
            engine_may_take: Duration::ZERO,
            engine_asked_every: Duration::ZERO,
            computer_memory_mb: Some(16_384),
            ..EngineResize::with_settings(&root.join("state"), settings)
        }
    }

    fn text(memory_mb: u32) -> String {
        format!(
            "{{\n  \"SettingsVersion\": 43,\n  \"MemoryMiB\": {memory_mb},\n  \"Token\": \"a-secret\"\n}}"
        )
    }

    fn settings(&self) -> PathBuf {
        self.root.join("docker/settings-store.json")
    }

    fn change_desktop(&self, change: impl FnOnce(&mut Desktop)) {
        change(&mut self.desktop.lock().unwrap());
    }

    fn ask(&self, memory_mb: u32, confirmed: &[&str]) -> Result<String, ResizeRefusal> {
        let confirmed = confirmed.iter().map(|name| (*name).into()).collect();
        let actor = PlaybookDecisionActor::Local;
        self.resize
            .request(&self.containers, memory_mb, confirmed, actor)
    }

    /// Asks for it and carries it out.
    fn give(&self, memory_mb: u32) -> Value {
        let id = self.ask(memory_mb, &[]).unwrap();
        assert_eq!(self.resize.before_stop(&id, 0, 0), BeforeStop::GoOn);
        self.resize.carry_out(&id, &self.containers, &|| {});
        self.last()
    }

    fn last(&self) -> Value {
        assert!(!self.resize.is_working());
        self.resize.value()["history"][0].clone()
    }

    fn problem(&self) -> Value {
        self.resize
            .look(&self.containers, self.containers.machine());
        let value = self.resize.value();
        assert_eq!(value["possible"], value.get("problem").is_none());
        value["problem"].clone()
    }

    /// The server stops in the middle of `step` and is back.
    fn restarted_at(&mut self, step: Step, failure: Option<Failure>) {
        self.ask(WANTED, &[]).unwrap();
        self.resize.go_to(step, failure);
        self.resize = Self::opened(&self.root);
    }

    fn desktop_commands(&self) -> Vec<String> {
        let calls = self.cli.calls_of("desktop").into_iter();
        calls
            .map(|call| call[1].clone())
            .filter(|what| what != "status")
            .collect()
    }

    fn is_as_before(&self) -> bool {
        std::fs::read_to_string(self.settings()).unwrap() == Self::text(HAD)
            && self.desktop.lock().unwrap().runs
    }
}

#[test]
fn docker_gets_the_memory_and_nothing_else_changes() {
    let case = Case::new();
    assert!(case.problem().is_null());
    let value = case.resize.value();
    assert_eq!(value["currentMb"], HAD);
    assert_eq!(value["maximumMb"], 9_216);
    assert!(value.get("previousMb").is_none());

    let last = case.give(WANTED);
    assert_eq!(last["state"], "succeeded", "{last}");
    assert_eq!(last["fromMb"], HAD);
    assert_eq!(last["toMb"], WANTED);
    assert_eq!(last["requestedBy"], json!({ "kind": "local" }));
    assert_eq!(case.desktop_commands(), ["stop", "start"]);
    let text = std::fs::read_to_string(case.settings()).unwrap();
    assert_eq!(text, Case::text(WANTED));
    // Nothing of that file is kept.
    let kept = std::fs::read_to_string(case.root.join("state").join(FILE)).unwrap();
    assert!(!kept.contains("a-secret"));
    assert!(!kept.contains("\"change\":{"));

    // Back to the value before, which is the only way down.
    assert!(case.problem().is_null());
    assert_eq!(case.resize.value()["previousMb"], HAD);
    assert_eq!(case.ask(HAD - 1, &[]), Err(ResizeRefusal::OutOfRange));
    assert_eq!(case.give(HAD)["state"], "succeeded");
    assert!(case.is_as_before());
}

#[test]
fn an_engine_that_does_not_do_as_told_gets_its_old_value_back() {
    let after = |change: fn(&mut Desktop)| {
        let case = Case::new();
        case.change_desktop(change);
        let last = case.give(WANTED);
        (case, last)
    };
    for (change, failure) in [
        (
            (|desktop| desktop.broken_starts = vec![1]) as fn(&mut Desktop),
            "dockerDidNotStart",
        ),
        (|desktop| desktop.stubborn_mb = Some(HAD), "wrongMemory"),
        (|desktop| desktop.stops_fail = true, "dockerDidNotStop"),
    ] {
        let (case, last) = after(change);
        assert_eq!(last["state"], "takenBack", "{failure}");
        assert_eq!(last["failure"], failure);
        assert!(case.is_as_before(), "{failure}");
    }
    let (case, last) = after(|desktop| desktop.broken_starts = vec![1, 2]);
    assert_eq!(last["state"], "failed");
    let text = std::fs::read_to_string(case.settings()).unwrap();
    assert_eq!(text, Case::text(HAD));
}

#[test]
fn an_odd_file_refuses_before_anything_stops() {
    for odd in [
        "",
        "[]",
        "{",
        "{\"MemoryMiB\": 4096}",
        "{\"SettingsVersion\": \"43\", \"MemoryMiB\": 4096}",
        "{\"SettingsVersion\": 43, \"MemoryMiB\": \"4096\"}",
        "{\"SettingsVersion\": 43, \"MemoryMiB\": 0}",
    ] {
        let case = Case::new();
        std::fs::write(case.settings(), odd).unwrap();
        case.change_desktop(|desktop| desktop.stubborn_mb = Some(HAD));
        assert_eq!(case.problem(), "settingsUnreadable", "{odd}");
        assert_eq!(case.ask(WANTED, &[]), Err(ResizeRefusal::NotPossible));
        assert!(case.desktop_commands().is_empty());
    }
    let case = Case::new();
    case.change_desktop(|desktop| desktop.stubborn_mb = Some(HAD));
    std::fs::remove_file(case.settings()).unwrap();
    assert_eq!(case.problem(), "settingsUnreadable");

    // One that changed while runs finished.
    let case = Case::new();
    let id = case.ask(WANTED, &[]).unwrap();
    std::fs::write(case.settings(), Case::text(HAD + 1)).unwrap();
    case.resize.carry_out(&id, &case.containers, &|| {});
    assert_eq!(case.last()["failure"], "settingsUnreadable");
    assert!(case.desktop_commands().is_empty());
}

#[test]
fn it_is_only_offered_where_it_can_be_done() {
    let case = Case::new();
    case.change_desktop(|desktop| desktop.version = "Docker Desktop 4.36.0 (1)");
    assert_eq!(case.problem(), "dockerTooOld");
    case.change_desktop(|desktop| desktop.runs = false);
    assert_eq!(case.problem(), "engineNotAnswering");
    let mut elsewhere = Case::new();
    elsewhere.resize.settings = None;
    assert_eq!(elsewhere.problem(), "systemUnsupported");
    let mut small = Case::new();
    small.resize.computer_memory_mb = Some(8_192);
    assert_eq!(small.problem(), "computerTooSmall");
    let case = Case::new();
    for wrong in [HAD, 9_217] {
        assert_eq!(case.ask(wrong, &[]), Err(ResizeRefusal::OutOfRange));
    }
}

#[test]
fn containers_of_others_stop_only_when_an_admin_named_them() {
    let case = Case::new();
    case.change_desktop(|desktop| desktop.others = vec!["postgres-dev", "cache-dev"]);
    let shown = ResizeRefusal::OtherContainers(vec!["cache-dev".into(), "postgres-dev".into()]);
    assert_eq!(
        shown.other_containers().unwrap(),
        json!({ "count": 2, "names": ["cache-dev", "postgres-dev"] })
    );
    for confirmed in [
        &[][..],
        &["cache-dev"],
        &["cache-dev", "postgres-dev", "old"],
    ] {
        assert_eq!(case.ask(WANTED, confirmed), Err(shown.clone()));
    }
    let id = case.ask(WANTED, &["postgres-dev", "cache-dev"]).unwrap();
    // Another one came while runs finished: nobody agreed to that.
    case.change_desktop(|desktop| desktop.others.push("new"));
    case.resize.carry_out(&id, &case.containers, &|| {});
    assert_eq!(case.last()["state"], "cancelled");
    assert_eq!(case.last()["failure"], "otherContainers");
    assert!(case.desktop_commands().is_empty());
    // One that ended meanwhile is no reason to stop.
    let all = ["new", "postgres-dev", "cache-dev"];
    let id = case.ask(WANTED, &all).unwrap();
    case.change_desktop(|desktop| desktop.others = vec!["new"]);
    case.resize.carry_out(&id, &case.containers, &|| {});
    assert_eq!(case.last()["state"], "succeeded");
    // Nothing is done to any of them.
    for verb in ["stop", "rm", "start", "kill"] {
        assert!(case.cli.calls_of(verb).is_empty());
    }
}

#[test]
fn runs_finish_first_and_until_then_it_can_be_called_off() {
    let case = Case::new();
    let id = case.ask(WANTED, &[]).unwrap();
    assert_eq!(case.ask(WANTED, &[]), Err(ResizeRefusal::AlreadyWorking));
    assert_eq!(case.resize.before_stop(&id, 2, 0), BeforeStop::Wait);
    let change = case.resize.value()["change"].clone();
    assert_eq!(change["step"], "waitingForRuns");
    assert_eq!(change["runsLeft"], 2);
    assert_eq!(change["canCancel"], true);
    assert_eq!(
        case.resize.cancel("another"),
        Err(ResizeRefusal::NotRunning)
    );
    case.resize.cancel(&id).unwrap();
    assert_eq!(case.last()["state"], "cancelled");
    assert!(case.last().get("failure").is_none());
    assert_eq!(case.resize.before_stop(&id, 0, 0), BeforeStop::Over);

    // One that was called off does nothing to the next.
    let next = case.ask(WANTED, &[]).unwrap();
    case.resize.carry_out(&id, &case.containers, &|| {});
    assert!(case.resize.is_working());
    assert!(case.desktop_commands().is_empty());
    let late = termloop_platform::current_epoch_ms() + RUNS_MAY_TAKE_MS + 1;
    assert_eq!(case.resize.before_stop(&next, 1, late), BeforeStop::Over);
    assert_eq!(case.last()["failure"], "runsDidNotEnd");
    assert!(case.is_as_before());

    let id = case.ask(WANTED, &[]).unwrap();
    let refusals = Mutex::new(vec![]);
    case.resize.carry_out(&id, &case.containers, &|| {
        refusals.lock().unwrap().push(case.resize.cancel(&id));
    });
    let refusals = refusals.into_inner().unwrap();
    assert_eq!(refusals, vec![Err(ResizeRefusal::TooLate); 3]);
    assert_eq!(case.last()["state"], "succeeded");
}

#[test]
fn a_server_that_is_back_ends_what_it_began() {
    // Nothing was touched yet.
    let mut case = Case::new();
    case.restarted_at(Step::WaitingForRuns, None);
    assert_eq!(case.last()["state"], "cancelled");
    assert_eq!(case.last()["failure"], "serverRestarted");

    let mut case = Case::new();
    case.restarted_at(Step::Stopping, None);
    assert!(case.resize.is_working());
    case.resize.recover(Some(&case.containers), &|| {});
    assert_eq!(case.last()["state"], "takenBack");
    assert!(case.desktop_commands().is_empty());

    let wrong = Some(Failure::WrongMemory);
    for (step, failure, runs, set_to, state) in [
        // Stopped, and the value still the old one.
        (Step::Stopping, None, false, HAD, "takenBack"),
        (Step::Starting, None, false, WANTED, "takenBack"),
        (Step::Checking, None, false, WANTED, "takenBack"),
        // It came up meanwhile with what was wanted.
        (Step::Starting, None, true, WANTED, "succeeded"),
        (Step::Checking, None, true, WANTED, "succeeded"),
        (Step::TakingBack, wrong, false, WANTED, "takenBack"),
        (Step::TakingBack, wrong, true, HAD, "takenBack"),
    ] {
        let mut case = Case::new();
        case.restarted_at(step, failure);
        std::fs::write(case.settings(), Case::text(set_to)).unwrap();
        case.change_desktop(|desktop| desktop.runs = runs);
        case.resize.recover(Some(&case.containers), &|| {});
        let last = case.last();
        assert_eq!(last["state"], state, "{step:?} {runs} {set_to}");
        assert!(case.desktop.lock().unwrap().runs);
        if state == "takenBack" {
            assert!(case.is_as_before());
            let failure = failure.unwrap_or(Failure::ServerRestarted);
            assert_eq!(last["failure"], json!(failure));
        }
    }
    // Without the program nobody can tell.
    let mut case = Case::new();
    case.restarted_at(Step::Starting, None);
    case.resize.recover(None, &|| {});
    assert_eq!(case.last()["state"], "failed");
}

#[test]
fn a_link_is_not_followed() {
    let case = Case::new();
    let real = case.root.join("real.json");
    std::fs::rename(case.settings(), &real).unwrap();
    termloop_platform::test_support::create_directory_symlink(&real, &case.settings()).unwrap();
    assert_eq!(case.problem(), "settingsUnreadable");
}

#[test]
fn docker_that_is_missing_or_stopped_is_told_unless_we_stopped_it() {
    use ContainerRuntimeState::{Available, EngineNotAnswering, ProgramMissing};
    let case = Case::new();
    let state = || case.resize.runtime_state(&case.containers);
    assert_eq!(state(), Available);
    // Asked again only after a few seconds.
    case.change_desktop(|desktop| desktop.is_missing = true);
    assert_eq!(state(), Available);
    case.containers.forget_availability();
    assert_eq!(state(), ProgramMissing);
    case.change_desktop(|desktop| (desktop.is_missing, desktop.runs) = (false, false));
    case.containers.forget_availability();
    assert_eq!(state(), EngineNotAnswering);
    case.change_desktop(|desktop| desktop.runs = true);
    case.containers.forget_availability();
    assert_eq!(state(), Available);

    let told = Mutex::new(Vec::new());
    let watched = || {
        case.containers.forget_availability();
        told.lock()
            .unwrap()
            .push((case.desktop.lock().unwrap().runs, state()));
    };
    let id = case.ask(WANTED, &[]).unwrap();
    // It is still up while runs finish, so then a fault is a fault.
    case.change_desktop(|desktop| desktop.runs = false);
    case.containers.forget_availability();
    assert_eq!(state(), EngineNotAnswering);
    case.change_desktop(|desktop| desktop.runs = true);
    case.containers.forget_availability();
    assert_eq!(state(), Available);
    assert_eq!(case.resize.before_stop(&id, 0, 0), BeforeStop::GoOn);
    case.resize.carry_out(&id, &case.containers, &watched);
    let told = told.into_inner().unwrap();
    assert!(told.contains(&(false, Available)), "{told:?}");
    assert!(
        told.iter().all(|(_, state)| *state == Available),
        "{told:?}"
    );
    assert_eq!(state(), Available);

    // One that never came back is a fault again.
    case.change_desktop(|desktop| desktop.broken_starts = vec![2, 3]);
    let id = case.ask(HAD, &[]).unwrap();
    assert_eq!(case.resize.before_stop(&id, 0, 0), BeforeStop::GoOn);
    case.resize.carry_out(&id, &case.containers, &|| {});
    assert_eq!(state(), EngineNotAnswering);
}
