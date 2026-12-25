use super::*;
use termloop_domain::{
    AGENT_WORK_OPEN_MAX, AGENT_WORK_PER_PROJECT_MAX, AgentWorkFailure, AgentWorkOrigin,
    AgentWorkRecord, AgentWorkSource, AgentWorkState, PlaybookActionPullRequest,
    PlaybookActionPullRequestState, PlaybookActionRun, PlaybookActionState, PlaybookActionWork,
    PlaybookDecisionActor, PlaybookStepActionKind, PlaybookStepAnswer,
};

pub(crate) fn work(id: &str) -> AgentWorkRecord {
    AgentWorkRecord {
        id: id.into(),
        project_id: "project".into(),
        request_id: format!("request-{id}"),
        source: AgentWorkSource::Dashboard,
        requested_by: PlaybookDecisionActor::Local,
        base_branch: "develop".into(),
        title: "Add a page".into(),
        instructions: "Add it.\nTest it.".into(),
        team_agent_id: "writer".into(),
        team_agent_name: "Writer".into(),
        created_at_epoch_ms: 10,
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
    }
}

fn working(id: &str) -> AgentWorkRecord {
    AgentWorkRecord {
        state: AgentWorkState::Working,
        started_at_epoch_ms: Some(20),
        repository: Some("acme/widgets".into()),
        base_commit: Some("a".repeat(40)),
        branch: Some("termloop/1".into()),
        ..work(id)
    }
}

#[test]
fn work_only_moves_forward_and_a_restart_settles_what_ran() {
    let path = std::env::temp_dir().join(format!(
        "termloop-agent-work-{}.json",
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
            .contains("agent_work")
    );
    for id in ["a", "b", "c"] {
        store.queue_agent_work(&authority, work(id)).unwrap();
    }
    let mut repeated = work("d");
    repeated.request_id = "request-a".into();
    assert!(store.queue_agent_work(&authority, repeated).is_err());
    assert!(store.queue_agent_work(&authority, working("d")).is_err());

    let preparing = |id: &str| AgentWorkRecord {
        state: AgentWorkState::Preparing,
        ..work(id)
    };
    assert!(store.advance_agent_work(&authority, working("a")).is_err());
    store
        .advance_agent_work(&authority, preparing("a"))
        .unwrap();
    store
        .advance_agent_work(&authority, preparing("b"))
        .unwrap();
    let mut other_words = working("a");
    other_words.instructions = "Something else".into();
    assert!(store.advance_agent_work(&authority, other_words).is_err());
    store.advance_agent_work(&authority, working("a")).unwrap();
    let mut unnumbered = working("a");
    unnumbered.state = AgentWorkState::PushedAndOpened;
    unnumbered.finished_at_epoch_ms = Some(30);
    assert!(store.advance_agent_work(&authority, unnumbered).is_err());

    let mut reopened = Store::open(&path).unwrap();
    reopened
        .settle_agent_work_on_restart(&authority, 40)
        .unwrap();
    let states = reopened
        .agent_work()
        .iter()
        .map(|work| work.state)
        .collect::<Vec<_>>();
    assert_eq!(
        states,
        [
            AgentWorkState::Failed,
            AgentWorkState::Queued,
            AgentWorkState::Queued
        ]
    );
    assert_eq!(
        reopened.agent_work()[0].failure,
        Some(AgentWorkFailure::ServerRestarted)
    );
    assert_eq!(
        reopened.agent_work()[0].branch.as_deref(),
        Some("termloop/1")
    );
    reopened
        .delete_project_and_related_records(&authority, "project")
        .unwrap();
    assert!(reopened.agent_work().is_empty());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_project_has_bounded_open_work_and_keeps_the_newest() {
    let path = std::env::temp_dir().join(format!(
        "termloop-agent-work-{}.json",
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
    for index in 0..AGENT_WORK_OPEN_MAX {
        store
            .queue_agent_work(&authority, work(&format!("open-{index}")))
            .unwrap();
    }
    assert!(store.queue_agent_work(&authority, work("more")).is_err());
    let cancel = |store: &mut Store, id: &str| {
        store
            .advance_agent_work(
                &authority,
                AgentWorkRecord {
                    state: AgentWorkState::Cancelled,
                    finished_at_epoch_ms: Some(20),
                    ..work(id)
                },
            )
            .unwrap();
    };
    cancel(&mut store, "open-0");
    for index in 0..AGENT_WORK_PER_PROJECT_MAX {
        let id = format!("next-{index}");
        store.queue_agent_work(&authority, work(&id)).unwrap();
        cancel(&mut store, &id);
    }
    let kept = store.agent_work();
    assert_eq!(kept.len(), AGENT_WORK_PER_PROJECT_MAX);
    assert_eq!(kept[0].id, "open-1");
    assert!(kept.iter().all(|work| work.id != "open-0"));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_run_and_its_work_start_together_and_never_twice() {
    let path = std::env::temp_dir().join(format!(
        "termloop-agent-work-{}.json",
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
    let waiting = PlaybookActionRun {
        id: "run".into(),
        project_id: "project".into(),
        task_id: "task".into(),
        milestone_id: "step".into(),
        milestone_title: "Step".into(),
        entry: 0,
        head_commit: "a".repeat(40),
        answer: PlaybookStepAnswer::No,
        kind: PlaybookStepActionKind::PullRequest,
        created_at_epoch_ms: 1,
        state: PlaybookActionState::Waiting,
        reason: None,
        attempts: 0,
        last_attempt_at_epoch_ms: None,
        unconfirmed: false,
        comment_id: None,
        finished_at_epoch_ms: None,
        name: Some("Fix it".into()),
        message: None,
        waits: true,
        work: None,
        pull_request: None,
        sent_to: None,
        opened: Vec::new(),
        answered_by_agent: false,
        trial: false,
        note: None,
    };
    super::super::records::playbook_action::add_runs(&mut store.state, vec![waiting.clone()]);
    let running = PlaybookActionRun {
        state: PlaybookActionState::Running,
        attempts: 1,
        unconfirmed: true,
        work: Some(PlaybookActionWork {
            id: "one".into(),
            repository: "acme/widgets".into(),
            base_branch: "develop".into(),
        }),
        ..waiting
    };
    let asked = |id: &str| AgentWorkRecord {
        source: AgentWorkSource::Workflow,
        origin: Some(AgentWorkOrigin {
            action_run_id: "run".into(),
            milestone_title: "Step".into(),
            answer: PlaybookStepAnswer::No,
            pull_request_number: 7,
            commit: "a".repeat(40),
            evidence: "It does not start.".into(),
            finds_cause: true,
        }),
        ..work(id)
    };
    // Another request than the run names, and one that names no run.
    for wrong in [asked("two"), work("one")] {
        assert!(
            store
                .start_playbook_pull_request(&authority, running.clone(), wrong)
                .is_err()
        );
    }
    assert!(store.agent_work().is_empty());
    store
        .start_playbook_pull_request(&authority, running.clone(), asked("one"))
        .unwrap();

    let mut reopened = Store::open(&path).unwrap();
    assert!(
        reopened
            .start_playbook_pull_request(&authority, running.clone(), asked("two"))
            .is_err()
    );
    // Its work says how far it got, so a restart leaves the run alone.
    reopened
        .settle_outside_actions_on_restart(&authority, 5)
        .unwrap();
    assert_eq!(
        reopened.playbook_action_runs(),
        std::slice::from_ref(&running)
    );
    assert_eq!(reopened.agent_work().len(), 1);

    let opened = PlaybookActionPullRequest {
        repository: "acme/widgets".into(),
        number: 9,
        base_branch: "develop".into(),
        state: PlaybookActionPullRequestState::Open,
        shared: false,
        merge_commit: None,
        merged_at_epoch_ms: None,
    };
    reopened
        .update_playbook_action_run(
            &authority,
            PlaybookActionRun {
                state: PlaybookActionState::Done,
                unconfirmed: false,
                finished_at_epoch_ms: Some(6),
                pull_request: Some(opened.clone()),
                ..running
            },
        )
        .unwrap();
    let merged = PlaybookActionPullRequest {
        state: PlaybookActionPullRequestState::Merged,
        merge_commit: Some("b".repeat(40)),
        merged_at_epoch_ms: Some(7),
        ..opened.clone()
    };
    assert!(
        reopened
            .follow_playbook_pull_request(&authority, merged.clone())
            .unwrap()
    );
    for known in [merged, opened] {
        assert!(
            !reopened
                .follow_playbook_pull_request(&authority, known)
                .unwrap()
        );
    }
    std::fs::remove_file(path).unwrap();
}
