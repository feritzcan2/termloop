use super::playbook::{answer, project_with_pipeline};
use super::playbook_evaluation::evaluation;
use super::*;
use crate::schema_version::{TEAMS_SCHEMA_VERSION, to_write};
use termloop_domain::{
    IssueLinkProvider, IssueLinkSyncAuthority, McpToolDescription, McpToolName,
    PlaybookAnsweredFor, PlaybookDecisionActor, PlaybookDeterministicCheck,
    PlaybookDeterministicCheckKind, PlaybookGateKind, PlaybookHandDecision, PlaybookManualMove,
    PlaybookPipeline, PlaybookStepEvaluator, PlaybookStepVerdict, PlaybookTechnicalError,
    TaskSourceBranchNaming, TaskSourceImportPolicy, TaskSourceProvider, TaskSourceScope,
};

fn written(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn source(provider: TaskSourceProvider) -> TaskSourceConfiguration {
    let jira = provider == TaskSourceProvider::Jira;
    TaskSourceConfiguration {
        id: "source-1".into(),
        project_id: "project-a".into(),
        provider,
        name: "Work".into(),
        enabled: true,
        generation: 1,
        site_base_url: if jira {
            "https://example.atlassian.net".into()
        } else {
            termloop_domain::GITHUB_PULL_REQUEST_SITE_BASE_URL.into()
        },
        scope: TaskSourceScope::All,
        boards: vec![],
        statuses: vec![],
        import_policy: TaskSourceImportPolicy::Review,
        auto_import_active_task_limit: 5,
        refresh_interval_seconds: 900,
        ignored_external_ids: vec![],
        branch_naming: TaskSourceBranchNaming::Title,
        tracked_branches: if jira { vec![] } else { vec!["main".into()] },
        publish_verdicts: false,
        only_enabled_developers: false,
        created_at_epoch_ms: 1,
        updated_at_epoch_ms: 1,
    }
}

fn link(provider: IssueLinkProvider) -> IssueLink {
    let (external_ref, url) = match provider {
        IssueLinkProvider::Jira => ("PAY-7", "https://example.atlassian.net/browse/PAY-7"),
        IssueLinkProvider::PullRequest => {
            ("acme/payments#7", "https://github.com/acme/payments/pull/7")
        }
    };
    IssueLink {
        task_id: "task-1".into(),
        provider,
        external_ref: external_ref.into(),
        source_id: Some("source-1".into()),
        external_id: Some("7".into()),
        external_updated_at: Some("2026-12-01T10:00:00.000Z".into()),
        url: Some(url.into()),
        sync_authority: IssueLinkSyncAuthority::None,
        head_oid: None,
        pull_request_closed_unmerged: false,
    }
}

fn hand_answer(decision: PlaybookHandDecision) -> PlaybookStepProgress {
    PlaybookStepProgress {
        evaluator: PlaybookStepEvaluator::User,
        hand_decision: Some(decision),
        ..answer("task-1", PlaybookStepVerdict::Passed)
    }
}

fn manual_move(decision: PlaybookHandDecision) -> PlaybookManualMove {
    PlaybookManualMove {
        task_id: "task-1".into(),
        decision,
        from_passed_milestone_count: 0,
        to_passed_milestone_count: 1,
        playbook_revision: 1,
        moved_at_epoch_ms: 10,
    }
}

fn with_reason() -> PlaybookHandDecision {
    PlaybookHandDecision {
        reason: Some("Dana approved it in the meeting.".into()),
        ..PlaybookHandDecision::local()
    }
}

/// What a Desktop user has: a Playbook, a Jira source with an imported Task,
/// a check, and a step passed by hand.
fn desktop(label: &str) -> (PathBuf, Store) {
    let (path, mut store, _) = project_with_pipeline(label);
    let state = &mut store.state;
    state
        .task_source_configurations
        .push(source(TaskSourceProvider::Jira));
    state.issue_links.push(link(IssueLinkProvider::Jira));
    state.playbook_evaluations.push(evaluation("check-1", 1));
    state
        .playbook_step_progress
        .push(hand_answer(PlaybookHandDecision::local()));
    state
        .playbook_manual_moves
        .push(manual_move(PlaybookHandDecision::local()));
    store.persist().unwrap();
    (path, store)
}

#[test]
fn state_without_teams_data_stays_readable_for_an_older_daemon() {
    let (path, store) = desktop("schema-desktop");
    assert!(!store.state.configuration_versions.is_empty());
    assert_eq!(written(&path)["schema_version"], CURRENT_SCHEMA_VERSION);
    let bytes = fs::read(&path).unwrap();
    drop(store);
    // Opening it writes nothing.
    Store::open(&path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::remove_file(path).unwrap();
}

type Change = fn(&mut CurrentState);

const TEAMS_CHANGES: &[(&str, Change)] = &[
    ("environment setup", |state| {
        state
            .environment_setups
            .push(termloop_domain::EnvironmentSetup {
                project_id: state.projects[0].id.clone(),
                state: termloop_domain::EnvironmentSetupState::Cancelled,
                step: termloop_domain::EnvironmentSetupStep::Image,
                started_at_epoch_ms: 5,
                finished_at_epoch_ms: Some(9),
                failure: None,
                output: None,
                tools: vec![],
                build: None,
                source: None,
                agent_run: None,
            });
    }),
    ("step help", |state| {
        state.step_helps.push(termloop_domain::StepHelpRecord {
            id: "help-1".into(),
            project_id: state.projects[0].id.clone(),
            milestone_id: "tests".into(),
            milestone_title: "Do the tests pass?".into(),
            action: None,
            run_id: "check-1".into(),
            started_at_epoch_ms: 5,
            finished_at_epoch_ms: Some(9),
            state: termloop_domain::StepHelpState::Succeeded,
            detail: None,
            commands: None,
        });
    }),
    ("step trial", |state| {
        state.playbook_configurations[0].milestones[0].trials.push(
            termloop_domain::PlaybookStepTrial::open(None, "asked".into(), 1),
        );
    }),
    ("outside tool", |state| {
        state.outside_tools.allowed = vec!["mcp__tracker__read".into()];
    }),
    ("move by hand with a reason", |state| {
        state.playbook_manual_moves = vec![manual_move(with_reason())];
    }),
    ("answer by hand with a reason", |state| {
        state.playbook_step_progress = vec![hand_answer(with_reason())];
    }),
    ("answer by a paired device", |state| {
        state.playbook_step_progress = vec![hand_answer(PlaybookHandDecision {
            actor: PlaybookDecisionActor::Device {
                device_id: "0123456789abcdef0123456789abcdef".into(),
                device_name: "Dana's laptop".into(),
            },
            reason: None,
        })];
    }),
    ("answer for a commit", |state| {
        state.playbook_step_progress[0].reviewed_head_oid = Some("a".repeat(40));
    }),
    ("answer without a run environment", |state| {
        state.playbook_step_progress = vec![PlaybookStepProgress {
            reading_only: true,
            ..answer("task-1", PlaybookStepVerdict::Waiting)
        }];
    }),
    ("answer that can stand", |state| {
        state.playbook_step_progress = vec![PlaybookStepProgress {
            answered_for: Some(PlaybookAnsweredFor {
                question: 1,
                pull_request: None,
                ci_results: None,
                review_feedback: None,
                standing: None,
                follows_branch: false,
                asks_outside: false,
            }),
            ..answer("task-1", PlaybookStepVerdict::Waiting)
        }];
    }),
    ("technical error", |state| {
        state.playbook_step_progress = vec![PlaybookStepProgress {
            technical_error: Some(PlaybookTechnicalError {
                needs: None,
                since_epoch_ms: 1,
            }),
            ..answer("task-1", PlaybookStepVerdict::Blocked)
        }];
    }),
    ("check by a Team agent", |state| {
        state.playbook_evaluations[0].team_agent_id = Some("reviewer".into());
    }),
    ("description of a new tool", |state| {
        state
            .mcp_tool_description_overrides
            .push(McpToolDescriptionOverride {
                tool: McpToolName::RequestReply,
                description: McpToolDescription::new("Answer the thread.".into()).unwrap(),
            });
    }),
    ("watched step", |state| {
        let step = &mut state.playbook_configurations[0].milestones[0];
        step.gate = PlaybookGateKind::Automatic;
        step.approver = None;
        step.keep_watching = true;
    }),
    ("step of a kept pipeline", |state| {
        let playbook = &mut state.playbook_configurations[0];
        let mut step = playbook.milestones[0].clone();
        step.id = "staging".into();
        step.gate = PlaybookGateKind::Automatic;
        step.approver = None;
        step.deterministic_check = Some(PlaybookDeterministicCheck {
            kind: PlaybookDeterministicCheckKind::ChangeReachedBranch,
            base_branch: Some("staging".into()),
        });
        playbook.saved_pipelines.push(PlaybookPipeline {
            name: "Release".into(),
            milestones: vec![step],
        });
    }),
    ("limit of step entries", |state| {
        state.playbook_configurations[0].max_step_entries = Some(3);
    }),
    ("pull request source", |state| {
        state.issue_links.clear();
        state.task_source_configurations = vec![source(TaskSourceProvider::GithubPullRequests)];
    }),
    ("pull request link", |state| {
        state.task_source_configurations = vec![source(TaskSourceProvider::GithubPullRequests)];
        state.issue_links = vec![link(IssueLinkProvider::PullRequest)];
    }),
    ("workflow version to go back to", |state| {
        let mut kept = state.configuration_versions[0].clone();
        kept.id = "kept-version".into();
        kept.sequence += 1;
        kept.in_history = true;
        state.configuration_versions.push(kept);
    }),
    ("applied workflow version", |state| {
        state.configuration_versions[0].applied_by = Some(PlaybookDecisionActor::Local);
    }),
];

#[test]
fn teams_data_is_written_where_an_older_daemon_refuses_it_and_loads_from_both_versions() {
    for (name, change) in TEAMS_CHANGES {
        let (path, mut store) = desktop("schema-teams");
        let before = store.state.clone();
        change(&mut store.state);
        assert_eq!(validation::invalid_state_rule(&store.state), None, "{name}");
        store.persist().unwrap();
        let teams = written(&path);
        assert_eq!(teams["schema_version"], TEAMS_SCHEMA_VERSION, "{name}");
        drop(store);

        let reopened = Store::open(&path).unwrap();
        assert_eq!(written(&path), teams, "{name}");
        assert_eq!(serde_json::to_value(&reopened.state).unwrap(), teams);
        drop(reopened);

        // Written by a build from before there was a 68.
        let mut unmarked = teams.clone();
        unmarked["schema_version"] = json!(CURRENT_SCHEMA_VERSION);
        fs::write(&path, serde_json::to_vec(&unmarked).unwrap()).unwrap();
        let mut store = Store::open(&path).unwrap();
        assert_eq!(written(&path), teams, "{name}");

        // With the last of it gone the older version is right again.
        store.state = before;
        store.persist().unwrap();
        assert_eq!(
            written(&path)["schema_version"],
            CURRENT_SCHEMA_VERSION,
            "{name}"
        );
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn an_older_schema_with_teams_data_is_migrated_to_the_teams_version() {
    let (path, mut store) = desktop("schema-older");
    store.state.outside_tools.allowed = vec!["mcp__tracker__read".into()];
    store.persist().unwrap();
    let teams = written(&path);
    let mut older = teams.clone();
    older["schema_version"] = json!(66);
    fs::write(&path, serde_json::to_vec(&older).unwrap()).unwrap();
    Store::open(&path).unwrap();
    assert_eq!(written(&path), teams);
    fs::remove_file(path).unwrap();
}

#[test]
fn a_later_schema_is_refused_and_left_alone() {
    let (path, store) = desktop("schema-later");
    drop(store);
    let mut later = written(&path);
    later["schema_version"] = json!(TEAMS_SCHEMA_VERSION + 1);
    let bytes = serde_json::to_vec(&later).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        Store::open(&path),
        Err(StoreError::UnsupportedSchema(69))
    ));
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::remove_file(path).unwrap();
}

/// 43 tools existed before Teams. A new one that a daemon from then would
/// refuse in a saved description belongs in `tool_is_new`.
#[test]
fn every_new_tool_is_decided_on() {
    let known = McpToolName::ALL
        .into_iter()
        .filter(|tool| {
            let state = CurrentState {
                mcp_tool_description_overrides: vec![McpToolDescriptionOverride {
                    tool: *tool,
                    description: McpToolDescription::new("Text".into()).unwrap(),
                }],
                ..CurrentState::default()
            };
            to_write(&state) == CURRENT_SCHEMA_VERSION
        })
        .count();
    assert_eq!(known, 43);
}
