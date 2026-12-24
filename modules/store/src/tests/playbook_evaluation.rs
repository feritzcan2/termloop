use super::*;
use termloop_domain::{PlaybookEvaluationOutcome as Outcome, PlaybookEvaluationRecord};

pub(crate) fn evaluation(id: &str, time: u64) -> PlaybookEvaluationRecord {
    PlaybookEvaluationRecord {
        id: id.into(),
        project_id: "project-a".into(),
        task_id: "task-1".into(),
        task_title: "Original task".into(),
        milestone_id: "pr-approved".into(),
        milestone_title: "PR approved".into(),
        source_session_id: Some("source".into()),
        source_name: Some("Implementer".into()),
        session_id: format!("fork-{id}"),
        agent_id: "codex".into(),
        model: "gpt-6-luna".into(),
        permission: "plan".into(),
        started_at_epoch_ms: time,
        finished_at_epoch_ms: None,
        outcome: Outcome::InProgress,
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
        team_agent_id: None,
    }
}

fn fixture(label: &str) -> (std::path::PathBuf, Store, CoreWriteAuthority) {
    let path = std::env::temp_dir().join(format!(
        "termloop-evaluation-{label}-{}.json",
        termloop_platform::generate_opaque_id()
    ));
    let mut store = Store::open(&path).unwrap();
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project-a".into(),
                name: "Project".into(),
                folder_path: "/tmp/project-a".into(),
            },
        )
        .unwrap();
    (path, store, authority)
}

#[test]
fn evaluation_results_survive_missing_sessions_and_restart_without_rewriting_completed_results() {
    let (path, mut store, authority) = fixture("restart");
    let started = evaluation("one", 1);
    store
        .start_playbook_evaluation(&authority, started.clone())
        .unwrap();
    let revision = store.revision();
    store
        .start_playbook_evaluation(&authority, started.clone())
        .unwrap();
    assert_eq!(store.revision(), revision);
    let mut finished = started.clone();
    finished.outcome = Outcome::Waiting;
    finished.finished_at_epoch_ms = Some(5);
    finished.evidence = "Awaiting reviewer approval.".into();
    let mut changed_snapshot = finished.clone();
    changed_snapshot.source_name = Some("A different agent".into());
    assert!(matches!(
        store.finish_playbook_evaluation(&authority, changed_snapshot),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.playbook_evaluations(), &[started]);
    store
        .finish_playbook_evaluation(&authority, finished.clone())
        .unwrap();
    let revision = store.revision();
    store
        .finish_playbook_evaluation(&authority, finished.clone())
        .unwrap();
    assert_eq!(store.revision(), revision);
    store
        .start_playbook_evaluation(&authority, evaluation("two", 10))
        .unwrap();
    drop(store);
    let mut reopened = Store::open(&path).unwrap();
    reopened
        .interrupt_playbook_evaluations_on_restart(&authority, 11)
        .unwrap();
    assert_eq!(reopened.playbook_evaluations()[0], finished);
    assert_eq!(
        reopened.playbook_evaluations()[1].outcome,
        Outcome::Interrupted
    );
    assert_eq!(
        reopened.playbook_evaluations()[1].finished_at_epoch_ms,
        Some(11)
    );
    assert_eq!(
        Store::open(&path).unwrap().playbook_evaluations(),
        reopened.playbook_evaluations()
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn evaluation_retention_evicts_oldest_finished_receipt_and_preserves_in_progress() {
    let (path, mut store, authority) = fixture("retention");
    store
        .start_playbook_evaluation(&authority, evaluation("running", 0))
        .unwrap();
    for i in 1..=201 {
        let mut record = evaluation(&i.to_string(), i);
        store
            .start_playbook_evaluation(&authority, record.clone())
            .unwrap();
        record.outcome = Outcome::Passed;
        record.finished_at_epoch_ms = Some(i + 1);
        record.evidence = "Verified.".into();
        store
            .finish_playbook_evaluation(&authority, record)
            .unwrap();
    }
    let records = store.playbook_evaluations();
    assert_eq!(records.len(), 200);
    assert!(records.iter().any(|r| r.id == "running"));
    assert!(!records.iter().any(|r| r.id == "1" || r.id == "2"));
    assert!(records.iter().any(|r| r.id == "201"));
    store
        .delete_project_and_related_records(&authority, "project-a")
        .unwrap();
    assert!(
        Store::open(&path)
            .unwrap()
            .playbook_evaluations()
            .is_empty()
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn version_63_migrates_to_empty_evaluation_history() {
    let (path, store, _) = fixture("migration");
    drop(store);
    let mut old: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    old["schema_version"] = json!(63);
    old.as_object_mut().unwrap().remove("playbook_evaluations");
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let reopened = Store::open(&path).unwrap();
    assert!(reopened.playbook_evaluations().is_empty());
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(persisted["schema_version"], CURRENT_SCHEMA_VERSION);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_fresh_evaluator_has_no_source_agent_and_a_half_named_source_is_rejected() {
    let (path, mut store, authority) = fixture("fresh");
    let mut fresh = evaluation("fresh", 1);
    fresh.source_session_id = None;
    fresh.source_name = None;
    store
        .start_playbook_evaluation(&authority, fresh.clone())
        .unwrap();
    let mut half = evaluation("half", 2);
    half.source_name = None;
    assert!(matches!(
        store.start_playbook_evaluation(&authority, half),
        Err(StoreError::ConstraintViolation)
    ));
    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.playbook_evaluations(), &[fresh]);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn finishing_records_the_evaluator_findings_but_keeps_the_agent_claim() {
    use termloop_domain::{
        PlaybookAgentReportStatus, PlaybookCriterionCheck, PlaybookCriterionStatus,
        PlaybookEvaluationAgentReport,
    };
    let (_path, mut store, authority) = fixture("findings");
    let mut started = evaluation("one", 1);
    started.agent_report = Some(PlaybookEvaluationAgentReport {
        status: PlaybookAgentReportStatus::Reached,
        evidence: "Opened PR #7 and all tests pass.".into(),
        reported_at_epoch_ms: 1,
    });
    store
        .start_playbook_evaluation(&authority, started.clone())
        .unwrap();
    let mut finished = started.clone();
    finished.outcome = Outcome::Passed;
    finished.finished_at_epoch_ms = Some(5);
    finished.evidence = "PR #7 approved.".into();
    finished.pull_request_number = Some(7);
    finished.criteria = vec![PlaybookCriterionCheck {
        criterion: "A reviewer approved the PR".into(),
        status: PlaybookCriterionStatus::Met,
        evidence: "Approved by a reviewer at 12:01.".into(),
    }];
    let mut rewritten_claim = finished.clone();
    rewritten_claim.agent_report = None;
    assert!(matches!(
        store.finish_playbook_evaluation(&authority, rewritten_claim),
        Err(StoreError::ConstraintViolation)
    ));
    store
        .finish_playbook_evaluation(&authority, finished.clone())
        .unwrap();
    assert_eq!(store.playbook_evaluations(), &[finished]);
}
