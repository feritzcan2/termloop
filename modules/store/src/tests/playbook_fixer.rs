use super::*;
use termloop_domain::{FIXER_SUMMARY_MAX_BYTES, PlaybookFixerOutcome, PlaybookFixerRunRecord};

fn run(id: &str, head: char, attempt: u32) -> PlaybookFixerRunRecord {
    PlaybookFixerRunRecord {
        id: id.into(),
        project_id: "project".into(),
        task_id: "task".into(),
        milestone_id: "review".into(),
        milestone_title: "PR review".into(),
        team_agent_id: "fixer".into(),
        team_agent_name: "Fixer".into(),
        head_commit: head.to_string().repeat(40),
        attempt,
        started_at_epoch_ms: 10,
        finished_at_epoch_ms: None,
        outcome: PlaybookFixerOutcome::InProgress,
        pushed_commit: None,
        summary: None,
        reason: None,
        commands: None,
    }
}

#[test]
fn attempts_are_spent_at_the_start_and_bounded_per_step_and_commit() {
    let path = std::env::temp_dir().join(format!(
        "termloop-fixer-runs-{}.json",
        termloop_platform::generate_opaque_id()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project".into(),
                name: "project".into(),
                folder_path: "/tmp/project".into(),
            },
        )
        .unwrap();
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("playbook_fixer_runs")
    );
    let start = |store: &mut Store, value: PlaybookFixerRunRecord, max| {
        store.start_playbook_fixer_run(&authority, value, max)
    };
    assert!(start(&mut store, run("a", 'a', 1), 0).is_err());
    start(&mut store, run("a", 'a', 1), 2).unwrap();
    // The same commit again, a wrong count, and a repeated id.
    assert!(start(&mut store, run("b", 'a', 2), 2).is_err());
    assert!(start(&mut store, run("b", 'b', 1), 2).is_err());
    assert!(start(&mut store, run("a", 'b', 2), 2).is_err());
    let finished = PlaybookFixerRunRecord {
        finished_at_epoch_ms: Some(20),
        outcome: PlaybookFixerOutcome::Pushed,
        pushed_commit: Some("b".repeat(40)),
        summary: Some("Fixed it".into()),
        commands: Some(termloop_domain::PlaybookRunCommands {
            ran: 3,
            failed: 1,
            last_exit_code: Some(0),
        }),
        ..run("a", 'a', 1)
    };
    let mut contradictory = finished.clone();
    contradictory.commands.as_mut().unwrap().failed = 4;
    assert!(
        store
            .finish_playbook_fixer_run(&authority, contradictory)
            .is_err()
    );
    let mut other = finished.clone();
    other.head_commit = "c".repeat(40);
    assert!(store.finish_playbook_fixer_run(&authority, other).is_err());
    store
        .finish_playbook_fixer_run(&authority, finished.clone())
        .unwrap();
    assert!(
        store
            .finish_playbook_fixer_run(&authority, finished.clone())
            .is_err()
    );
    start(&mut store, run("b", 'b', 2), 2).unwrap();
    assert!(start(&mut store, run("c", 'c', 3), 2).is_err());
    // Another step of the Task has its own attempts.
    let mut elsewhere = run("d", 'a', 1);
    elsewhere.milestone_id = "verify".into();
    start(&mut store, elsewhere, 2).unwrap();

    let mut reopened = Store::open(&path).unwrap();
    reopened
        .interrupt_playbook_fixer_runs_on_restart(&authority, 30)
        .unwrap();
    let runs = reopened.playbook_fixer_runs();
    assert_eq!(runs[0], finished);
    assert!(
        runs[1..].iter().all(|run| {
            run.outcome == PlaybookFixerOutcome::NothingPushed && run.reason.is_some()
        })
    );
    reopened
        .delete_project_and_related_records(&authority, "project")
        .unwrap();
    assert!(reopened.playbook_fixer_runs().is_empty());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn last_words_fill_only_what_an_ended_run_does_not_say() {
    use termloop_domain::AgentRunKind;

    let path = std::env::temp_dir().join(format!(
        "termloop-last-words-{}.json",
        termloop_platform::generate_opaque_id()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    let project = ProjectRecord {
        id: "project".into(),
        name: "project".into(),
        folder_path: "/tmp/project".into(),
    };
    store.insert_project(&authority, project).unwrap();
    let keep = |store: &mut Store, kind, id: &str, words: &str| {
        store
            .keep_last_words(&authority, kind, id, |max| {
                words[..words.len().min(max)].into()
            })
            .unwrap()
    };
    store
        .start_playbook_fixer_run(&authority, run("a", 'a', 1), 2)
        .unwrap();
    assert!(!keep(&mut store, AgentRunKind::Fix, "a", "At work."));
    let nothing = PlaybookFixerRunRecord {
        finished_at_epoch_ms: Some(20),
        outcome: PlaybookFixerOutcome::NothingPushed,
        reason: Some("It ended.".into()),
        ..run("a", 'a', 1)
    };
    store
        .finish_playbook_fixer_run(&authority, nothing)
        .unwrap();
    assert!(!keep(&mut store, AgentRunKind::Check, "a", "Another kind."));
    assert!(!keep(&mut store, AgentRunKind::Fix, "a", ""));
    let long = "x".repeat(2_000);
    assert!(keep(&mut store, AgentRunKind::Fix, "a", &long));
    assert!(!keep(&mut store, AgentRunKind::Fix, "a", "Later."));
    let summary = store.playbook_fixer_runs()[0].summary.clone().unwrap();
    assert_eq!(summary, long[..FIXER_SUMMARY_MAX_BYTES]);
    // It reads back as a valid record.
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.playbook_fixer_runs()[0].summary, Some(summary));
    let _ = std::fs::remove_file(path);
}
