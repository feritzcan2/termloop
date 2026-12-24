use std::sync::Arc;

use super::*;
use crate::ContainerRuntime;
use crate::runtime::playbook_evaluation::run_container::tests::{FakeCli, exited};
use crate::runtime::playbook_evaluation::run_container::{ContainerProgram, SERVER_IDENTITY_FILE};

const MINUTE: u64 = 60_000;

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "termloop-server-health-{}",
            termloop_platform::generate_opaque_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn with_containers(&self, cli: Arc<FakeCli>) -> ServerActivity {
        ServerActivity {
            containers: Some(Arc::new(ContainerRuntime::with_cli(
                ContainerProgram::Docker,
                &self.0,
                cli,
            ))),
            ..ServerActivity::default()
        }
    }

    /// As if this server had started a container before.
    fn identify(&self, cli: &Arc<FakeCli>) {
        let runtime = ContainerRuntime::with_cli(ContainerProgram::Docker, &self.0, cli.clone());
        assert!(
            runtime
                .remaining_run_parts()
                .is_some_and(|parts| parts.is_empty())
        );
        assert!(cli.calls.lock().unwrap().is_empty());
        std::fs::write(self.0.join(SERVER_IDENTITY_FILE), "0a".repeat(16)).unwrap();
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn now() -> u64 {
    termloop_platform::current_epoch_ms()
}

#[test]
fn a_server_nobody_looks_at_writes_nothing_and_reports_nothing() {
    let folder = Folder::new();
    let health = ServerHealth::new(&folder.0, 5);
    let report = health.report(ServerHealthSpan::Day, &[], now());
    assert_eq!(report["points"], json!([]));
    assert_eq!(report["measures"], json!([]));
    assert_eq!(report["leftBehind"], json!({"items": [], "notChecked": []}));
    assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 0);
}

#[test]
fn takes_one_sample_a_minute_that_outlives_the_server() {
    let folder = Folder::new();
    let start = now() / MINUTE * MINUTE;
    let health = ServerHealth::new(&folder.0, start - 1);
    for second in [0, 15, 30, 45, 60] {
        health.look(&ServerActivity::default(), start + second * 1_000);
    }
    let end = start + 2 * MINUTE;
    let report = health.report(ServerHealthSpan::Day, &[], end);
    assert_eq!(report["measures"].as_array().unwrap().len(), 7);
    // Nobody measured the directory, which is not the same as empty.
    let directory = &report["measures"][4];
    assert_eq!(directory["measure"], "stateDirectoryBytes");
    assert_eq!(directory.get("value"), None);
    assert_eq!(directory["trend"], "notEnoughHistory");
    // Not every system says.
    if let Some(memory) = report["measures"][0].get("value") {
        assert!(memory.as_u64().unwrap() > 1_000_000);
        assert_eq!(report["measures"][2]["value"], 0);
    }

    health.measure_state_directory(&ServerActivity::default(), end);
    let restarted = ServerHealth::new(&folder.0, end);
    restarted.look(&ServerActivity::default(), end + 1_000);
    let report = restarted.report(ServerHealthSpan::Week, &[], end + 1_000);
    assert_eq!(report["restartsAtEpochMs"], json!([end]));
    assert_eq!(report["points"].as_array().unwrap().len(), 2);
    let lines = std::fs::read_to_string(folder.0.join(DIRECTORY).join(SAMPLES_FILE)).unwrap();
    assert_eq!(lines.lines().count(), 3);
}

#[test]
fn a_damaged_directory_does_not_stop_it() {
    let folder = Folder::new();
    std::fs::write(folder.0.join(DIRECTORY), "not a directory").unwrap();
    let health = ServerHealth::new(&folder.0, 1);
    health.look(&ServerActivity::default(), now());
    let report = health.report(ServerHealthSpan::Day, &[], now());
    assert_eq!(report["points"].as_array().unwrap().len(), 1);

    let folder = Folder::new();
    std::fs::create_dir(folder.0.join(DIRECTORY)).unwrap();
    std::fs::write(
        folder.0.join(DIRECTORY).join(REMEMBERED_FILE),
        "{\"boot\":3",
    )
    .unwrap();
    let health = ServerHealth::new(&folder.0, 1);
    health.look(&ServerActivity::default(), now());
    assert_eq!(
        health.report(ServerHealthSpan::Day, &[], now())["leftBehind"]["items"],
        json!([])
    );
}

#[test]
fn lists_the_containers_and_networks_of_ended_runs_and_removes_none() {
    let folder = Folder::new();
    let cli = FakeCli::new(|call| match (call[0].as_str(), call[1].as_str()) {
        ("ps", _) => exited(0, "termloop-run-a\told-run\nsomebody-elses\told-run\n"),
        ("network", "ls") => exited(0, "termloop-run-a\n"),
        ("network", "inspect") => exited(0, "termloop-run-a\told-run\n"),
        _ => exited(1, ""),
    });
    folder.identify(&cli);
    let activity = folder.with_containers(cli.clone());
    let health = ServerHealth::new(&folder.0, 1);
    let start = now();
    health.look(&activity, start);
    health.look_at_checkouts_and_containers(&activity, start);
    let items = |at| health.report(ServerHealthSpan::Day, &[], at)["leftBehind"]["items"].clone();
    assert_eq!(items(start + 9 * MINUTE), json!([]));
    let found = items(start + 10 * MINUTE);
    assert_eq!(found.as_array().unwrap().len(), 2, "{found}");
    assert_eq!(found[0]["kind"], "container");
    assert_eq!(found[1]["kind"], "network");
    assert_eq!(found[0]["sinceEpochMs"], start);
    for call in cli.calls.lock().unwrap().iter() {
        assert!(matches!(call[0].as_str(), "ps" | "network"), "{call:?}");
        assert!(!call.contains(&"rm".to_owned()), "{call:?}");
    }
}

#[test]
fn an_engine_that_does_not_answer_is_said_and_not_taken_for_nothing() {
    let folder = Folder::new();
    let cli = FakeCli::new(|_| None);
    folder.identify(&cli);
    let activity = folder.with_containers(cli);
    let health = ServerHealth::new(&folder.0, 1);
    health.look(&activity, now());
    health.look_at_checkouts_and_containers(&activity, now());
    let report = health.report(ServerHealthSpan::Day, &[], now());
    let not_checked = report["leftBehind"]["notChecked"].as_array().unwrap();
    assert!(not_checked.contains(&json!("containers")));

    // No Project has a run environment: nothing to ask, nothing to say.
    health.look_at_checkouts_and_containers(&ServerActivity::default(), now());
    let report = health.report(ServerHealthSpan::Day, &[], now());
    let not_checked = report["leftBehind"]["notChecked"].as_array().unwrap();
    assert!(!not_checked.contains(&json!("containers")));
}

#[test]
fn reports_each_projects_work_folders_with_the_sizes_the_last_walk_found() {
    use crate::runtime::work_folders::BusyWorkFolder;
    let folder = Folder::new();
    let clone = folder.0.join("teams-repositories/acme/payments");
    let pool = folder
        .0
        .join("teams-evaluation-worktrees/used/termloop-evaluation-1");
    for (directory, bytes) in [(&clone, 3_000_000), (&pool, 1_000_000)] {
        std::fs::create_dir_all(directory).unwrap();
        std::fs::write(directory.join("file"), vec![1; bytes]).unwrap();
    }
    let activity = ServerActivity {
        projects: vec![
            (
                "used".into(),
                termloop_platform::canonical_existing_directory_path(&clone).unwrap(),
            ),
            ("unused".into(), folder.0.join("elsewhere")),
        ],
        ..ServerActivity::default()
    };
    let folders = ["used", "unused"].map(|id| ProjectWorkFolders {
        project_id: id.into(),
        busy: vec![],
        waiting: 0,
    });
    let health = ServerHealth::new(&folder.0, 1);
    let rows = |folders: &[ProjectWorkFolders]| {
        health.report(ServerHealthSpan::Day, folders, now())["workFolders"].clone()
    };
    // Nobody measured yet, and a report does not.
    let unmeasured = json!({
        "projectId": "used", "placeCount": 2, "busy": [], "waitingCount": 0, "everUsed": true,
    });
    assert_eq!(rows(&folders)[0], unmeasured);
    health.measure_state_directory(&activity, now());
    let measured = rows(&folders);
    // Not every system says how large a folder is.
    if let Some(bytes) = measured[0].get("placesBytes") {
        assert!((1_000_000..1_200_000).contains(&bytes.as_u64().unwrap()));
        let clone = measured[0]["repositoryBytes"].as_u64().unwrap();
        assert!((3_000_000..3_200_000).contains(&clone));
    }
    assert_eq!(
        measured[1],
        json!({"projectId": "unused", "placeCount": 2, "busy": [], "waitingCount": 0, "everUsed": false})
    );

    let busy = ProjectWorkFolders {
        project_id: "unused".into(),
        busy: vec![
            BusyWorkFolder {
                since_epoch_ms: 7,
                run: RunLabel {
                    project_id: Some("unused".into()),
                    kind: Some(termloop_domain::AgentRunKind::Fix),
                    id: Some("run-1".into()),
                    title: Some("Retry deliveries".into()),
                },
                step: Some("Review".into()),
                warm_up: false,
            },
            BusyWorkFolder {
                since_epoch_ms: 8,
                run: RunLabel::default(),
                step: None,
                warm_up: true,
            },
        ],
        waiting: 3,
    };
    let row = &rows(&[busy])[0];
    assert_eq!(row["everUsed"], true);
    assert_eq!(row["waitingCount"], 3);
    assert_eq!(
        row["busy"],
        json!([
            {"sinceEpochMs": 7, "title": "Retry deliveries", "step": "Review", "run": {"kind": "fix", "id": "run-1"}},
            {"sinceEpochMs": 8, "cacheWarmUp": true},
        ])
    );
    assert!(
        !rows(&folders)
            .to_string()
            .contains(folder.0.to_str().unwrap())
    );
}
