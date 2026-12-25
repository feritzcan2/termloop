use std::path::{Path, PathBuf};

use termloop_domain::{
    AGENT_RUNS_PER_KIND_MAX, AgentRun, AgentRunKind, AgentRunNote,
    PLAYBOOK_EVALUATIONS_PER_PROJECT_MAX, PlaybookActionRun, PlaybookActionState,
    PlaybookEvaluationOutcome, PlaybookEvaluationRecord, PlaybookStepActionKind,
    PlaybookStepAnswer, ProjectRecord, TaskRecord, TaskStatus,
};

use super::*;
use crate::issue_core_write_authority_for_composition as authority;
use crate::tests::{agent_work::work, playbook_evaluation::evaluation};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "termloop-run-history-{}",
            termloop_platform::generate_opaque_id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn state(&self) -> PathBuf {
        self.0.join("state.v1.json")
    }

    fn file(&self, project_id: &str) -> PathBuf {
        self.0.join(DIRECTORY).join(format!("{project_id}.jsonl"))
    }

    fn open(&self) -> Store {
        let mut store = Store::open(self.state()).unwrap();
        store.keep_run_history(&authority(), true);
        store
    }

    fn with_projects(&self, ids: &[&str]) -> Store {
        let mut store = self.open();
        for id in ids {
            let project = ProjectRecord {
                id: (*id).into(),
                name: "Project".into(),
                folder_path: format!("/tmp/{id}"),
            };
            store.insert_project(&authority(), project).unwrap();
        }
        store
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn finished(index: u64) -> PlaybookEvaluationRecord {
    PlaybookEvaluationRecord {
        outcome: PlaybookEvaluationOutcome::Passed,
        finished_at_epoch_ms: Some(index + 1),
        evidence: "Verified.".into(),
        ..evaluation(&format!("check-{index}"), index)
    }
}

fn check(store: &mut Store, index: u64) {
    let started = evaluation(&format!("check-{index}"), index);
    store
        .start_playbook_evaluation(&authority(), started)
        .unwrap();
    store
        .finish_playbook_evaluation(&authority(), finished(index))
        .unwrap();
}

/// Fills the current state, so that the next check makes the oldest leave.
fn full(store: &mut Store) {
    store.state.playbook_evaluations = (0..PLAYBOOK_EVALUATIONS_PER_PROJECT_MAX as u64)
        .map(finished)
        .collect();
}

fn past(store: &mut Store, project_id: &str) -> Vec<String> {
    store.read_run_history(project_id);
    let mut runs = store
        .project_run_history(project_id)
        .unwrap()
        .runs()
        .map(|run| (run.run().at_epoch_ms(), run.run().id().to_owned()))
        .collect::<Vec<_>>();
    runs.sort();
    runs.into_iter().map(|(_, id)| id).collect()
}

fn append(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

#[test]
fn a_check_that_leaves_the_state_is_kept_beside_it() {
    let folder = Folder::new();
    let mut store = folder.with_projects(&["project-a"]);
    full(&mut store);
    check(&mut store, 1_000);
    // One already looked at follows along.
    assert_eq!(past(&mut store, "project-a"), ["check-0"]);
    check(&mut store, 1_001);
    assert_eq!(past(&mut store, "project-a"), ["check-0", "check-1"]);
    assert_eq!(
        store.playbook_evaluations().len(),
        PLAYBOOK_EVALUATIONS_PER_PROJECT_MAX
    );
    // The document knows nothing of it, so an older build opens it as ever.
    let document = fs::read_to_string(folder.state()).unwrap();
    assert!(!document.contains("pending_runs") && !document.contains("\"check-0\""));
    drop(store);
    let mut reopened = folder.open();
    assert_eq!(past(&mut reopened, "project-a"), ["check-0", "check-1"]);
    let history = reopened.project_run_history("project-a").unwrap();
    assert!(
        history
            .runs()
            .any(|run| run.run() == AgentRun::Check(&finished(0)))
    );
}

#[test]
fn a_desktop_keeps_what_it_always_did_and_writes_nothing_more() {
    let folder = Folder::new();
    let mut store = folder.with_projects(&["project-a"]);
    store.keep_run_history(&authority(), false);
    full(&mut store);
    check(&mut store, 1_000);
    store.note_agent_run(
        &authority(),
        "project-a",
        "check-1000",
        AgentRunNote::default(),
    );
    assert!(!folder.0.join(DIRECTORY).exists());
    assert_eq!(
        store.playbook_evaluations().len(),
        PLAYBOOK_EVALUATIONS_PER_PROJECT_MAX
    );
}

#[test]
fn a_write_that_fails_or_is_taken_back_leaves_the_run_in_the_state() {
    let folder = Folder::new();
    let mut store = folder.with_projects(&["project-a"]);
    full(&mut store);
    let transaction = store.begin_transaction(&authority()).unwrap();
    store
        .start_playbook_evaluation(&authority(), evaluation("check-1000", 1_000))
        .unwrap();
    store.roll_back_transaction(&authority(), transaction);
    assert!(past(&mut store, "project-a").is_empty());
    assert_eq!(store.playbook_evaluations()[0].id, "check-0");

    // Nothing can take the place of a folder that is not empty.
    fs::remove_file(folder.state()).unwrap();
    fs::create_dir_all(folder.state().join("in-the-way")).unwrap();
    assert!(
        store
            .start_playbook_evaluation(&authority(), evaluation("check-1000", 1_000))
            .is_err()
    );
    // Like a crash in between: it is in both, and never in neither.
    assert_eq!(store.playbook_evaluations()[0].id, "check-0");
    assert_eq!(past(&mut store, "project-a"), ["check-0"]);
}

#[test]
fn a_damaged_file_costs_only_what_cannot_be_read() {
    let folder = Folder::new();
    let mut store = folder.with_projects(&["project-a"]);
    full(&mut store);
    check(&mut store, 1_000);
    drop(store);
    let file = folder.file("project-a");
    append(
        &file,
        b"\xff\xfe not json\n{\"line\":\"run\",\"run\":{\"kind\":\"check\",\"rec",
    );
    let mut reopened = folder.open();
    check(&mut reopened, 1_001);
    assert_eq!(past(&mut reopened, "project-a"), ["check-0", "check-1"]);
    drop(reopened);

    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let mut reopened = folder.open();
    assert!(past(&mut reopened, "project-a").is_empty());
    check(&mut reopened, 1_002);
    assert!(
        reopened
            .playbook_evaluations()
            .iter()
            .any(|run| run.id == "check-1002")
    );
}

#[test]
fn a_deleted_project_takes_its_runs_along() {
    let folder = Folder::new();
    let mut store = folder.with_projects(&["project-a", "project"]);
    full(&mut store);
    check(&mut store, 1_000);
    store.note_agent_run(&authority(), "project", "work-1", AgentRunNote::default());
    assert!(folder.file("project-a").exists());
    store
        .delete_project_and_related_records(&authority(), "project-a")
        .unwrap();
    assert!(!folder.file("project-a").exists());
    assert!(past(&mut store, "project-a").is_empty());
    assert!(folder.file("project").exists());
    drop(store);
    // An older build knows nothing of the files of what it deletes.
    fs::write(folder.file("deleted-elsewhere"), b"{}\n").unwrap();
    drop(folder.open());
    assert!(!folder.file("deleted-elsewhere").exists());
    assert!(folder.file("project").exists());
    // A state that is gone says nothing about them.
    fs::remove_file(folder.state()).unwrap();
    drop(folder.open());
    assert!(folder.file("project").exists());
}

#[test]
fn the_newest_of_each_kind_are_kept_and_a_large_file_shrinks_to_them() {
    let folder = Folder::new();
    let mut store = folder.with_projects(&["project-a"]);
    full(&mut store);
    let kept = AGENT_RUNS_PER_KIND_MAX - PLAYBOOK_EVALUATIONS_PER_PROJECT_MAX;
    let extra = 40;
    let mut lines = Vec::new();
    for index in 0..(kept + extra) as u64 {
        let run = PastAgentRun::Check(finished(index));
        serde_json::to_writer(&mut lines, &Line::Run { run }).unwrap();
        lines.push(b'\n');
    }
    for id in ["check-0", "check-50", "gone"] {
        let note = AgentRunNote {
            agent_name: Some(id.into()),
            ..AgentRunNote::default()
        };
        let line = Line::Note {
            id: id.into(),
            note,
        };
        serde_json::to_writer(&mut lines, &line).unwrap();
        lines.push(b'\n');
    }
    fs::create_dir_all(folder.0.join(DIRECTORY)).unwrap();
    fs::write(folder.file("project-a"), &lines).unwrap();
    let runs = past(&mut store, "project-a");
    assert_eq!((runs.len(), runs[0].as_str()), (kept, "check-40"));

    store
        .run_history
        .compact_at
        .insert("project-a".into(), lines.len() as u64);
    store.note_agent_run(
        &authority(),
        "project-a",
        "check-199",
        AgentRunNote::default(),
    );
    let compacted = fs::read_to_string(folder.file("project-a")).unwrap();
    // The three runs in the current state and here keep their notes.
    assert_eq!(compacted.lines().count(), kept + 3);
    assert!(!compacted.contains("gone"));
    drop(store);
    let mut reopened = folder.open();
    assert_eq!(past(&mut reopened, "project-a"), runs);
    let history = reopened.project_run_history("project-a").unwrap();
    assert_eq!(
        history.note("check-50").unwrap().agent_name.as_deref(),
        Some("check-50")
    );
}

#[test]
fn runs_of_a_deleted_task_and_checks_of_a_deleted_agent_keep_their_names() {
    let folder = Folder::new();
    let mut store = folder.with_projects(&["project-a"]);
    let task = TaskRecord {
        id: "task-1".into(),
        project_id: "project-a".into(),
        title: "Retry failed payments".into(),
        brief: None,
        developer_notes: vec![],
        status: TaskStatus::Open,
        archived_at_epoch_ms: None,
        branch: None,
        worktree: None,
        worktree_generation: 0,
        steward_brief_markdown: String::new(),
        steward_brief_revision: 1,
        rank: 0,
        created_at_epoch_ms: 1,
        updated_at_epoch_ms: 1,
    };
    store.insert_task(&authority(), task).unwrap();
    store.state.playbook_action_runs.push(PlaybookActionRun {
        id: "action-1".into(),
        project_id: "project-a".into(),
        task_id: "task-1".into(),
        milestone_id: "step".into(),
        milestone_title: "Merged".into(),
        entry: 0,
        head_commit: "a".repeat(40),
        answer: PlaybookStepAnswer::Yes,
        kind: PlaybookStepActionKind::Agent,
        created_at_epoch_ms: 1,
        state: PlaybookActionState::Done,
        reason: None,
        attempts: 1,
        last_attempt_at_epoch_ms: Some(2),
        unconfirmed: false,
        comment_id: None,
        finished_at_epoch_ms: Some(3),
        name: Some("Tell the team".into()),
        message: None,
        waits: false,
        work: None,
        pull_request: None,
        sent_to: None,
        opened: Vec::new(),
        answered_by_agent: false,
        trial: false,
        note: None,
    });
    store.delete_task(&authority(), "task-1").unwrap();
    assert!(store.playbook_action_runs().is_empty());
    assert_eq!(past(&mut store, "project-a"), ["action-1"]);
    let title = |store: &Store, id: &str| {
        let note = store.project_run_history("project-a").unwrap().note(id);
        note.and_then(|note| note.task_title.clone())
    };
    assert_eq!(
        title(&store, "action-1").as_deref(),
        Some("Retry failed payments")
    );

    let agent = termloop_domain::TeamAgent {
        id: "log-reader".into(),
        name: "Log reader".into(),
        description: "Reads logs".into(),
        instructions: "Read them.".into(),
        provider: "claude".into(),
        model: None,
        reasoning: None,
        permission: Default::default(),
        outside_tools: vec![],
        outside_services: vec![],
    };
    let revision = store.save_team_agent(&authority(), agent, 0).unwrap();
    let mut of_agent = finished(5);
    of_agent.team_agent_id = Some("log-reader".into());
    store.state.playbook_evaluations.push(of_agent);
    store
        .delete_team_agent(&authority(), "log-reader", revision)
        .unwrap();
    let history = store.project_run_history("project-a").unwrap();
    assert_eq!(
        history.note("check-5").unwrap().agent_name.as_deref(),
        Some("Log reader")
    );
}

#[test]
fn a_reset_assistant_forgets_the_checks_and_nothing_else() {
    let mut history = ProjectRunHistory::default();
    history.add(Line::Run {
        run: PastAgentRun::Check(finished(1)),
    });
    history.add(Line::Run {
        run: PastAgentRun::Work(work("work-1")),
    });
    history.add(Line::ChecksDeleted);
    let kinds = history
        .runs()
        .map(|run| run.run().kind())
        .collect::<Vec<_>>();
    assert_eq!(kinds, [AgentRunKind::Work]);
}

#[test]
fn a_turn_is_kept_with_the_request_that_it_ended_in_or_not_at_all() {
    let folder = Folder::new();
    let mut store = folder.with_projects(&["project-a", "project-b"]);
    let request = crate::tests::request::request("1");
    store.keep_request(&authority(), request.clone()).unwrap();
    let mut turn = termloop_domain::RequestTurnRecord::current(&request).unwrap();
    let mut next = request.clone();
    let running = store.keep_request_after_turn(&authority(), next.clone(), turn.clone());
    assert!(running.is_err());

    turn.failed(termloop_domain::RequestFailure::NoAnswer, 20);
    let mut elsewhere = next.clone();
    elsewhere.id = "other".into();
    assert!(
        store
            .keep_request_after_turn(&authority(), elsewhere, turn.clone())
            .is_err()
    );
    next.fail(
        termloop_domain::RequestFailure::NoAnswer,
        None,
        "post".into(),
        20,
    );
    store
        .keep_request_after_turn(&authority(), next, turn.clone())
        .unwrap();
    assert_eq!(past(&mut store, "project-a"), [turn.id.clone()]);
    assert!(past(&mut store, "project-b").is_empty());
    assert_eq!(past(&mut folder.open(), "project-a"), [turn.id]);
}
