use std::path::PathBuf;

use super::*;
use crate::project::MANAGED_REPOSITORIES_DIRECTORY;
use crate::runtime::server_activity::AgentAtWork;

const NOW: u64 = 1_800_000_000_000;
const MINUTE: u64 = 60_000;

fn process(id: u32, parent: u32) -> RunningProcess {
    RunningProcess {
        process_id: id,
        parent_id: parent,
        started: u64::from(id) * 10,
        name: format!("program-{id}"),
    }
}

fn label(title: &str) -> RunLabel {
    RunLabel {
        project_id: Some("project-1".into()),
        title: Some(title.into()),
        ..RunLabel::default()
    }
}

fn agent(root: Option<u32>, at_work: bool) -> AgentAtWork {
    AgentAtWork {
        key: "session-1:1".into(),
        root_process: root,
        at_work,
        label: label("Fix the totals"),
    }
}

fn at_work(agents: Vec<AgentAtWork>) -> ServerActivity {
    ServerActivity {
        agents,
        ..ServerActivity::default()
    }
}

fn look(left: &mut LeftBehind, agents: Vec<AgentAtWork>, running: &[RunningProcess], now: u64) {
    left.look_at_processes(&at_work(agents), running, |_| None, now);
    left.measure(running, |id| Some(u64::from(id)));
}

#[test]
fn a_process_that_outlives_its_agent_is_found_even_when_it_left_the_tree() {
    let mut left = LeftBehind::new(Remembered::default(), "boot");
    let all = [
        process(1, 0),
        process(10, 1),
        process(11, 10),
        process(12, 11),
    ];
    left.look_at_processes(&at_work(vec![agent(Some(10), true)]), &all, |_| None, NOW);
    // The daemon itself and what is not below the agent do not count.
    assert_eq!(left.measure(&all, |_| Some(5)), (15, 3));
    assert_eq!(left.items(NOW + 60 * MINUTE), []);

    // The agent is gone; what it started now belongs to process 1.
    let rest = [process(1, 0), process(12, 1), process(13, 12)];
    let over = NOW + MINUTE;
    look(&mut left, vec![], &rest, over);
    assert_eq!(left.items(over + 9 * MINUTE), []);
    let items = left.items(over + 10 * MINUTE);
    assert_eq!(
        items,
        [LeftBehindItem {
            kind: LeftBehindKind::Processes,
            name: "program-13, program-12".into(),
            count: Some(2),
            bytes: Some(25),
            since_epoch_ms: over,
            label: label("Fix the totals"),
        }]
    );

    // It ended, and another process got its id.
    let mut other = process(12, 1);
    other.started = 999;
    look(&mut left, vec![], &[process(1, 0), other], over + MINUTE);
    assert_eq!(left.items(over + 60 * MINUTE), []);
    look(&mut left, vec![], &[process(1, 0)], over + 60 * MINUTE);
    assert_eq!(left.remembered().agents.len(), 0);
}

#[test]
fn a_process_that_left_the_tree_unseen_is_known_by_its_session() {
    use std::cell::RefCell;
    let mut left = LeftBehind::new(Remembered::default(), "boot");
    let asked = RefCell::new(Vec::new());
    let session_of = |id| {
        asked.borrow_mut().push(id);
        match id {
            20 => Some("session-1".to_owned()),
            30 => Some("another-server".to_owned()),
            _ => None,
        }
    };
    let running = [process(1, 0), process(10, 1)];
    left.look_at_processes(
        &at_work(vec![agent(Some(10), true)]),
        &running,
        session_of,
        NOW,
    );
    let rest = [
        process(1, 0),
        process(20, 1),
        process(21, 20),
        process(30, 1),
    ];
    for minute in [1, 2] {
        left.look_at_processes(&at_work(vec![]), &rest, session_of, NOW + minute * MINUTE);
    }
    assert_eq!(left.measure(&rest, |_| Some(5)), (10, 2));
    // Each is asked once, and none below one that is known.
    assert_eq!(*asked.borrow(), [1, 20, 30]);
    let items = left.items(NOW + 11 * MINUTE);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].name, "program-21, program-20");
}

#[test]
fn an_agent_whose_run_is_over_is_left_behind_until_it_is_at_work_again() {
    let mut left = LeftBehind::new(Remembered::default(), "boot");
    let running = [process(10, 1)];
    look(&mut left, vec![agent(Some(10), false)], &running, NOW);
    assert_eq!(left.items(NOW + 10 * MINUTE).len(), 1);
    look(
        &mut left,
        vec![agent(Some(10), true)],
        &running,
        NOW + MINUTE,
    );
    assert_eq!(left.items(NOW + 60 * MINUTE), []);
}

#[test]
fn a_restart_of_the_server_keeps_what_it_knew_and_one_of_the_machine_does_not() {
    let mut left = LeftBehind::new(Remembered::default(), "boot");
    let running = [process(10, 1)];
    look(&mut left, vec![agent(Some(10), true)], &running, NOW);
    let saved = serde_json::to_vec(left.remembered()).unwrap();

    for (boot, found) in [("boot", 1), ("another", 0)] {
        let remembered = serde_json::from_slice(&saved).unwrap();
        let mut left = LeftBehind::new(remembered, boot);
        look(&mut left, vec![], &running, NOW + MINUTE);
        assert_eq!(left.items(NOW + 30 * MINUTE).len(), found, "{boot}");
    }
}

fn part(name: &str, run_id: Option<&str>) -> RunPart {
    RunPart {
        is_network: false,
        name: name.into(),
        run_id: run_id.map(str::to_owned),
    }
}

#[test]
fn a_container_is_left_behind_only_while_it_is_listed_and_its_run_is_over() {
    let mut left = LeftBehind::new(Remembered::default(), "boot");
    let mut activity = ServerActivity::default();
    activity.runs.insert("run-1".into(), label("Fix"));
    left.look_at_processes(&activity, &[], |_| None, NOW);
    let parts = || vec![part("one", Some("run-1")), part("unknown", None)];
    assert!(ended_run_parts(&activity, parts()).is_empty());

    let kinds = [LeftBehindKind::Container, LeftBehindKind::Network];
    let over = ServerActivity::default();
    let ended = ended_run_parts(&over, parts());
    assert_eq!(ended.len(), 2);
    left.look_at_things(&kinds, ended, NOW + 5 * MINUTE);
    // The first is known to be over since its run was last at work.
    let items = left.items(NOW + 10 * MINUTE);
    assert_eq!(items.len(), 1);
    assert_eq!(
        (items[0].name.as_str(), items[0].since_epoch_ms),
        ("one", NOW)
    );
    assert_eq!(items[0].label, label("Fix"));
    assert_eq!(left.items(NOW + 15 * MINUTE).len(), 2);

    // A look at checkouts says nothing about containers.
    left.look_at_things(&[LeftBehindKind::Checkout], vec![], NOW + 15 * MINUTE);
    assert_eq!(left.items(NOW + 15 * MINUTE).len(), 2);
    left.look_at_things(&kinds, vec![], NOW + 16 * MINUTE);
    assert_eq!(left.items(NOW + 60 * MINUTE), []);
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "termloop-left-behind-{}",
            termloop_platform::generate_opaque_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self(termloop_platform::canonical_existing_directory_path(&root).unwrap())
    }

    fn add(&self, name: &str) {
        std::fs::create_dir_all(self.0.join(name)).unwrap();
    }

    fn unneeded(&self, activity: &ServerActivity) -> Vec<String> {
        let found = unneeded_checkouts(&self.0, activity);
        found.into_iter().map(|found| found.name).collect()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_pooled_checkout_waits_for_its_next_run_and_is_not_left_behind() {
    let folder = Folder::new();
    let beyond = workspace_slots().max().unwrap() + 1;
    for slot in 0..=beyond {
        let name = slot_name(slot);
        folder.add(&format!(
            "{EVALUATION_WORKTREES_DIRECTORY}/project-1/{name}"
        ));
        folder.add(&format!("{EVALUATION_WORKTREES_DIRECTORY}/gone/{name}"));
    }
    let mut activity = ServerActivity {
        projects: vec![("project-1".into(), "/elsewhere".into())],
        ..ServerActivity::default()
    };
    let beyond = slot_name(beyond);
    assert_eq!(
        folder.unneeded(&activity),
        [
            format!("{EVALUATION_WORKTREES_DIRECTORY}/gone"),
            format!("{EVALUATION_WORKTREES_DIRECTORY}/project-1/{beyond}"),
        ]
    );
    // A run of the Project may be in any of them.
    activity.runs.insert("run-1".into(), label("Fix"));
    assert_eq!(
        folder.unneeded(&activity),
        [format!("{EVALUATION_WORKTREES_DIRECTORY}/gone")]
    );
    // Without a single Project nothing can be told.
    activity.projects.clear();
    assert!(folder.unneeded(&activity).is_empty());
}

#[test]
fn a_clone_and_a_commit_folder_are_left_behind_only_when_nothing_can_need_them() {
    let folder = Folder::new();
    let clone = |name: &str| format!("{MANAGED_REPOSITORIES_DIRECTORY}/acme/{name}");
    folder.add(&clone("used"));
    folder.add(&clone("unused"));
    folder.add(&format!("{MANAGED_REPOSITORIES_DIRECTORY}/.staging/half"));
    folder.add(&format!("{CHECKOUTS_FOLDER}/commit"));
    let activity = |oldest| ServerActivity {
        projects: vec![("project-1".into(), folder.0.join(clone("used")))],
        oldest_change_run_at: oldest,
        ..ServerActivity::default()
    };
    let commit = format!("{CHECKOUTS_FOLDER}/commit");
    assert_eq!(folder.unneeded(&activity(None)), [clone("unused"), commit]);
    assert_eq!(folder.unneeded(&activity(Some(1))), [clone("unused")]);
}

#[test]
fn a_checkout_is_measured_once_and_only_when_it_is_claimed() {
    let mut left = LeftBehind::new(Remembered::default(), "boot");
    let found = || {
        vec![Found {
            kind: LeftBehindKind::Checkout,
            name: "teams-repositories/acme/old".into(),
            run_id: None,
            project_id: None,
        }]
    };
    left.look_at_things(&[LeftBehindKind::Checkout], found(), NOW);
    assert!(left.unmeasured_checkouts(NOW).is_empty());
    let later = NOW + 10 * MINUTE;
    left.look_at_things(&[LeftBehindKind::Checkout], found(), later);
    let unmeasured = left.unmeasured_checkouts(later);
    assert_eq!(unmeasured.len(), 1);
    left.checkout_measured(unmeasured[0].clone(), Some(70));
    left.look_at_things(&[LeftBehindKind::Checkout], found(), later);
    assert!(left.unmeasured_checkouts(later).is_empty());
    assert_eq!(left.items(later)[0].bytes, Some(70));
}
