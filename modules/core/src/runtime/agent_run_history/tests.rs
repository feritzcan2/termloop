use super::*;
use crate::runtime::playbook_evaluation::run_commands::tests::Run;
use termloop_domain::{PlaybookDecisionActor, PlaybookEvaluationRecord};

const SECOND: &str = "project-b";

struct Runs {
    run: Run,
}

impl Runs {
    fn new() -> Self {
        let mut run = Run::new("read");
        let folder = run.root.join("second");
        std::fs::create_dir_all(&folder).unwrap();
        let runtime = &mut run.runtime;
        runtime
            .store
            .insert_project(
                &runtime.write_authority,
                termloop_domain::ProjectRecord {
                    id: SECOND.into(),
                    name: "Second".into(),
                    folder_path: folder.to_string_lossy().into_owned(),
                },
            )
            .unwrap();
        runtime.keep_run_history(true);
        Self { run }
    }

    /// A check that started at `at` and ended a second later, or runs.
    fn check(&mut self, project: &str, id: &str, at: u64, outcome: PlaybookEvaluationOutcome) {
        let started = PlaybookEvaluationRecord {
            id: id.into(),
            project_id: project.into(),
            task_id: "pr-task".into(),
            task_title: "Retry failed payments".into(),
            milestone_id: "step".into(),
            milestone_title: "Reviewed".into(),
            source_session_id: None,
            source_name: None,
            session_id: format!("session-{id}"),
            agent_id: "claude".into(),
            model: "default".into(),
            permission: "plan".into(),
            started_at_epoch_ms: at,
            finished_at_epoch_ms: None,
            outcome: PlaybookEvaluationOutcome::InProgress,
            evidence: String::new(),
            agent_report: None,
            criteria: vec![],
            pull_request_number: None,
            rewound_to: None,
            steward_wake: None,
            exit_taken: None,
            commands: None,
            reading_only: false,
            trial: false,
            team_agent_id: Some("removed-agent".into()),
        };
        let runtime = &mut self.run.runtime;
        runtime
            .store
            .start_playbook_evaluation(&runtime.write_authority, started.clone())
            .unwrap();
        if outcome != PlaybookEvaluationOutcome::InProgress {
            let finished = PlaybookEvaluationRecord {
                outcome,
                evidence: "Read it.".into(),
                finished_at_epoch_ms: Some(at + 1_000),
                ..started
            };
            runtime
                .store
                .finish_playbook_evaluation(&runtime.write_authority, finished)
                .unwrap();
        }
    }

    fn list(&mut self, params: Value) -> Value {
        self.run.runtime.handle("agentRun.list", params).unwrap()
    }
}

fn ids(rows: &Value) -> Vec<&str> {
    let rows = rows.as_array().unwrap().iter();
    rows.map(|row| row["id"].as_str().unwrap()).collect()
}

#[test]
fn pages_go_on_where_they_ended_while_new_runs_arrive() {
    use PlaybookEvaluationOutcome::{InProgress, Passed};
    let mut runs = Runs::new();
    let project = runs.run.project.clone();
    // More than the current state keeps, so the older ones left it.
    for index in 0..230u64 {
        // Some at the same moment, in two Projects.
        let project = if index % 2 == 0 { &project } else { SECOND };
        runs.check(
            project,
            &format!("run-{index:03}"),
            1_000 + index / 4,
            Passed,
        );
    }
    for index in 230..460u64 {
        runs.check(
            &project,
            &format!("run-{index:03}"),
            1_000 + index / 4,
            Passed,
        );
    }
    runs.check(&project, "at-work", 5_000, InProgress);
    let kept = runs.run.runtime.store.playbook_evaluations();
    assert_eq!(
        kept.iter().filter(|run| run.project_id == project).count(),
        200
    );

    let first = runs.list(json!({"limit": 100}));
    assert_eq!(ids(&first["current"]), ["at-work"]);
    // All that match, not only those on the page.
    assert_eq!(first["total"], 461);
    let mut seen = ids(&first["entries"])
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut cursor = first["nextCursor"].clone();
    let mut arrivals = 0;
    while cursor.is_string() {
        arrivals += 1;
        runs.check(
            &project,
            &format!("late-{arrivals}"),
            9_000 + arrivals,
            Passed,
        );
        let page = runs.list(json!({"limit": 100, "cursor": cursor}));
        assert_eq!(page["current"], json!([]));
        assert!(page.get("total").is_none());
        seen.extend(ids(&page["entries"]).into_iter().map(str::to_owned));
        cursor = page["nextCursor"].clone();
    }
    let mut expected = (0..460)
        .map(|index| format!("run-{index:03}"))
        .collect::<Vec<_>>();
    expected.reverse();
    assert_eq!(seen, expected);

    // One Project, and the size a caller cannot exceed.
    let second = runs.list(json!({"projectId": SECOND}));
    assert_eq!(second["entries"].as_array().unwrap().len(), 50);
    assert!(ids(&second["current"]).is_empty());
    for refused in [
        json!({"cursor": "1:check"}),
        json!({"cursor": "x:check:a"}),
        json!({"page": 2}),
    ] {
        assert!(runs.run.runtime.handle("agentRun.list", refused).is_err());
    }
    assert!(
        runs.run
            .runtime
            .handle("agentRun.list", json!({"projectId": "gone"}))
            .is_err()
    );

    // The existing readers still see what the state holds.
    let history = runs
        .run
        .runtime
        .handle("playbook.evaluationHistory", json!({"projectId": project}))
        .unwrap();
    assert_eq!(history["entries"].as_array().unwrap().len(), 200);
    assert_eq!(history["retentionLimit"], 200);
}

#[test]
fn every_result_has_its_word_and_the_filter_finds_it() {
    use PlaybookEvaluationOutcome as Outcome;
    let mut runs = Runs::new();
    let project = runs.run.project.clone();
    for (index, (id, outcome)) in [
        ("running", Outcome::InProgress),
        ("passed", Outcome::Passed),
        ("blocked", Outcome::Blocked),
        ("rewound", Outcome::Waiting),
        ("interrupted", Outcome::Interrupted),
        ("failed", Outcome::Failed),
    ]
    .into_iter()
    .enumerate()
    {
        runs.check(&project, id, 1_000 + index as u64, outcome);
    }
    for (result, expected) in [
        ("running", vec!["running"]),
        ("yes", vec!["passed"]),
        ("no", vec!["blocked"]),
        ("waiting", vec!["rewound"]),
        ("failed", vec!["failed", "interrupted"]),
    ] {
        let page = runs.list(json!({"result": result}));
        let found = [ids(&page["current"]), ids(&page["entries"])].concat();
        assert_eq!(found, expected, "{result}");
    }
    let of =
        |runs: &mut Runs, params: Value| runs.list(params)["entries"].as_array().unwrap().len();
    assert_eq!(of(&mut runs, json!({"teamAgentId": "removed-agent"})), 5);
    assert_eq!(of(&mut runs, json!({"teamAgentId": "somebody"})), 0);
    assert_eq!(of(&mut runs, json!({"taskId": "pr-task"})), 5);
    assert_eq!(of(&mut runs, json!({"taskId": "other"})), 0);
}

#[test]
fn a_run_outlives_its_agent_its_step_and_its_task() {
    let mut runs = Runs::new();
    let project = runs.run.project.clone();
    runs.check(&project, "old", 1_000, PlaybookEvaluationOutcome::Passed);
    // Nothing was noted: what is not recorded is not there.
    let row = runs.list(json!({}))["entries"][0].clone();
    assert_eq!(row["title"], "Retry failed payments");
    assert_eq!(row["stepTitle"], "Reviewed");
    assert_eq!(row["taskId"], "pr-task");
    for missing in ["agentName", "model"] {
        assert!(row.get(missing).is_none(), "{missing}");
    }
    let runtime = &mut runs.run.runtime;
    runtime.store.note_agent_run(
        &runtime.write_authority,
        &project,
        "old",
        AgentRunNote {
            agent_name: Some("Log reader".into()),
            ..AgentRunNote::default()
        },
    );
    runtime
        .store
        .delete_task(&runtime.write_authority, "pr-task")
        .unwrap();
    let detail = runtime
        .handle(
            "agentRun.get",
            json!({"projectId": project, "kind": "check", "id": "old"}),
        )
        .unwrap();
    assert_eq!(detail["run"]["agentName"], "Log reader");
    assert_eq!(detail["run"]["title"], "Retry failed payments");
    assert!(detail["run"].get("taskId").is_none());
    assert_eq!(detail["evidence"], "Read it.");
    for missing in ["asked", "criteria", "commands", "commit"] {
        assert!(detail.get(missing).is_none(), "{missing}");
    }
    assert!(
        runtime
            .handle(
                "agentRun.get",
                json!({"projectId": project, "kind": "fix", "id": "old"}),
            )
            .is_err()
    );
}

#[test]
fn a_check_notes_what_it_was_asked() {
    let mut runs = Runs::new();
    let project = runs.run.project.clone();
    let claim = runs.run.claim("asked");
    runs.run.plan(&claim);
    let page = runs.list(json!({"result": "running"}));
    let row = &page["current"][0];
    assert_eq!(row["agentName"], "Reviewer");
    assert_eq!(row["provider"], "claude");
    assert_eq!(row["pullRequestNumber"], 7);
    let detail = runs
        .run
        .runtime
        .handle(
            "agentRun.get",
            json!({"projectId": project, "kind": "check", "id": "asked"}),
        )
        .unwrap();
    assert_eq!(detail["asked"], claim.result["step"]["completeWhen"]);
    assert!(detail["asked"].is_string());
    assert_eq!(detail["commit"].as_str().unwrap().len(), 40);
    // Nothing that identifies a Session or an account leaves here.
    assert!(!detail.to_string().contains("ession"));
}

#[test]
fn work_that_waits_comes_after_what_runs_and_a_desktop_notes_nothing() {
    let mut runs = Runs::new();
    let project = runs.run.project.clone();
    let work = |id: &str, at| AgentWorkRecord {
        id: id.into(),
        project_id: project.clone(),
        request_id: id.into(),
        source: termloop_domain::AgentWorkSource::Dashboard,
        requested_by: PlaybookDecisionActor::Local,
        base_branch: "main".into(),
        title: "Add a page".into(),
        instructions: "Add it.".into(),
        team_agent_id: "writer".into(),
        team_agent_name: "Writer".into(),
        created_at_epoch_ms: at,
        state: AgentWorkState::Queued,
        started_at_epoch_ms: None,
        finished_at_epoch_ms: None,
        repository: None,
        base_commit: None,
        branch: None,
        pushed_commit: None,
        pull_request_number: None,
        summary: None,
        failure: None,
        detail: None,
        commands: None,
        origin: None,
        request: None,
        finding: None,
    };
    let runtime = &mut runs.run.runtime;
    runtime
        .store
        .queue_agent_work(&runtime.write_authority, work("queued", 9_000))
        .unwrap();
    runs.check(
        &project,
        "running",
        1_000,
        PlaybookEvaluationOutcome::InProgress,
    );
    let page = runs.list(json!({}));
    assert_eq!(ids(&page["current"]), ["running", "queued"]);
    assert_eq!(page["current"][1]["result"], "waiting");
    assert_eq!(page["current"][1]["workState"], "queued");

    let runtime = &mut runs.run.runtime;
    runtime.keep_run_history(false);
    runtime.note_agent_run(
        &project,
        "running",
        Some("pr-task"),
        None,
        AgentRunNote::default(),
    );
    assert!(!runs.run.root.join("agent-runs.v1").exists());
}

#[test]
fn a_viewer_is_not_told_which_tool_is_in_use() {
    let now = json!({"kind": "tool", "sinceEpochMs": 1, "server": "Slack", "tool": "send message"});
    let mut answer = json!({"run": {"now": now}, "activity": {"entries": [], "leftOut": 0}});
    without_what_agents_say(&mut answer);
    let left = json!({"run": {"now": {"kind": "tool", "sinceEpochMs": 1}}});
    assert_eq!(answer, left);
}
