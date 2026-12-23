//! Control handlers for GitHub pull-request Task Sources.
//!
//! Pull-request sources share delete, refresh, and candidate import with Jira
//! sources, but they have their own create/update shapes and are listed only
//! in the optional `pullRequestSources` / `pullRequestCandidates` fields, so a
//! client that knows only Jira never sees them. They have no stored
//! credential: GitHub access goes through the daemon's `gh` client.

use serde_json::{Value, json};
use termloop_contract::current as protocol;
use termloop_core::{
    CoreError, TaskSourceRefreshOutcome, TaskSourceRefreshPlan, TaskSourceRefreshRequest,
    task_source_pull_request_view_json,
};

use super::super::AppState;

/// How often pull-request sources that publish verdicts are checked for
/// statuses or a comment to write. Each pass sends a bounded number of writes.
const VERDICT_PUBLICATION_TICK: tokio::time::Duration = tokio::time::Duration::from_secs(30);

/// Publishes Playbook verdicts of pull-request Tasks back to GitHub. A pass
/// is planned under the core lock, written with no lock held, and applied
/// under it again; passes never overlap. With no publishing source a pass is
/// empty and touches nothing.
pub(in crate::app) async fn run_verdict_publications(state: AppState) {
    let mut interval = tokio::time::interval(VERDICT_PUBLICATION_TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let pass = state
            .core
            .lock()
            .await
            .prepare_verdict_publication_pass(super::super::current_epoch_ms());
        if pass.is_empty() {
            continue;
        }
        // A join failure means the writes never reported back: nothing is
        // recorded, and the next pass plans them again.
        let executed = tokio::task::spawn_blocking({
            let pass = pass.clone();
            move || pass.execute()
        })
        .await
        .ok();
        let (changed, state_revision, observation_sequence) = {
            let mut core = state.core.lock().await;
            let outcomes = executed.unwrap_or_else(|| pass.abandoned());
            let changed = core
                .apply_verdict_publication_pass(outcomes, super::super::current_epoch_ms())
                .unwrap_or_else(|error| {
                    tracing::warn!(?error, "Recording published verdicts failed");
                    false
                });
            (changed, core.state_revision(), core.observation_sequence())
        };
        if changed {
            super::task_source::publish(&state, state_revision, observation_sequence).await;
        }
    }
}

pub(super) async fn create(params: Value, state: &AppState) -> Result<Value, CoreError> {
    let params = serde_json::from_value::<protocol::TaskSourcePullRequestCreateParams>(params)
        .expect("validated pull-request Task Source create params");
    let (mutation, view) = {
        let mut core = state.core.lock().await;
        let mutation = core.create_pull_request_task_source(
            termloop_platform::generate_opaque_id(),
            &params.project_id,
            params.name,
            params.tracked_branches,
            super::task_source::import_policy(params.import_policy),
            params.auto_import_active_task_limit,
            params.refresh_interval_seconds,
            params.expected_revision,
            super::super::current_epoch_ms(),
            params.publish_verdicts.unwrap_or(false),
            params.only_enabled_developers.unwrap_or(false),
        )?;
        let view = core.task_source_view_by_id(&mutation.source.id)?;
        (mutation, view)
    };
    super::task_source::publish(state, mutation.state_revision, view.observation_sequence).await;
    if params.only_enabled_developers == Some(true) {
        publish_developers(state, mutation.state_revision, view.observation_sequence).await;
    }
    Ok(json!({
        "source": task_source_pull_request_view_json(&view),
        "stateRevision": mutation.state_revision,
    }))
}

pub(super) async fn update(params: Value, state: &AppState) -> Result<Value, CoreError> {
    let params = serde_json::from_value::<protocol::TaskSourcePullRequestUpdateParams>(params)
        .expect("validated pull-request Task Source update params");
    let lock = super::task_source::refresh_lock(state, &params.source_id);
    let _guard = lock.lock().await;
    let (mutation, view) = {
        let mut core = state.core.lock().await;
        let mutation = core.update_pull_request_task_source(
            &params.source_id,
            params.name,
            params.enabled,
            params.tracked_branches,
            super::task_source::import_policy(params.import_policy),
            params.auto_import_active_task_limit,
            params.refresh_interval_seconds,
            params.expected_generation,
            params.expected_revision,
            super::super::current_epoch_ms(),
            params.publish_verdicts,
            params.only_enabled_developers,
        )?;
        let view = core.task_source_view_by_id(&mutation.source.id)?;
        (mutation, view)
    };
    super::task_source::publish(state, mutation.state_revision, view.observation_sequence).await;
    if params.only_enabled_developers.is_some() {
        publish_developers(state, mutation.state_revision, view.observation_sequence).await;
    }
    Ok(json!({
        "source": task_source_pull_request_view_json(&view),
        "stateRevision": mutation.state_revision,
    }))
}

/// Tells clients to read again which changes the Project works on.
pub(super) async fn publish_developers(
    state: &AppState,
    state_revision: u64,
    observation_sequence: u64,
) {
    super::super::invalidation::queue_commit_invalidation(
        state,
        super::super::invalidation::CommitImpact::Playbook,
        state_revision,
        observation_sequence,
    )
    .await;
}

/// Rejects a Jira-only command (credentials, boards, statuses, ignore) aimed
/// at a pull-request source.
pub(super) async fn reject_pull_request_source(
    state: &AppState,
    source_id: &str,
) -> Result<(), CoreError> {
    if state
        .core
        .lock()
        .await
        .task_source_is_pull_request(source_id)?
    {
        return Err(CoreError::InvalidParams("sourceId".into()));
    }
    Ok(())
}

/// Observes a pull-request refresh outside the core lock. `None` for a Jira
/// plan, which the caller observes with its stored credential.
pub(super) async fn observe(plan: &TaskSourceRefreshPlan) -> Option<TaskSourceRefreshOutcome> {
    let TaskSourceRefreshRequest::PullRequests(request) = &plan.request else {
        return None;
    };
    let request = request.clone();
    Some(
        tokio::task::spawn_blocking(move || request.observe())
            .await
            .unwrap_or(TaskSourceRefreshOutcome::Failure {
                reason: termloop_core::TaskSourceFailure::ProviderUnavailable,
                retry_after_seconds: None,
            }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use termloop_core::{
        CoreRuntime, TaskBranchBinding, TaskSourceCandidateSnapshot, TaskSourceObservation,
        TaskSourcePullRequestFacts, task_source_pull_request_candidate_json,
    };

    #[test]
    fn pull_request_projections_satisfy_the_protocol_schema() {
        let root = std::env::temp_dir().join(format!(
            "termloop-server-pr-projection-{}-{}",
            std::process::id(),
            termloop_platform::current_epoch_ms()
        ));
        std::fs::create_dir_all(root.join("project")).unwrap();
        let mut core = CoreRuntime::open(
            root.join("state.json"),
            termloop_terminal::TerminalService::default(),
            1,
        )
        .unwrap();
        let project = core
            .handle(
                "project.create",
                json!({"name":"Project","folderPath":root.join("project")}),
            )
            .unwrap();
        let project_id = project["id"].as_str().unwrap().to_owned();
        let revision = core.state_revision();
        let created = core
            .create_pull_request_task_source(
                "pr-source".into(),
                &project_id,
                "PRs".into(),
                vec!["main".into(), "release/2.0".into()],
                "review",
                5,
                300,
                revision,
                10,
                false,
                false,
            )
            .unwrap();
        let view = core.task_source_view_by_id("pr-source").unwrap();
        assert!(protocol::validate_method_result(
            "taskSource.pullRequestCreate",
            &json!({
                "source": task_source_pull_request_view_json(&view),
                "stateRevision": created.state_revision,
            })
        ));
        let plan = core
            .prepare_task_source_refresh("pr-source", 1, 20)
            .unwrap();
        core.apply_task_source_refresh(
            plan,
            TaskSourceRefreshOutcome::Observed(Box::new(TaskSourceObservation {
                candidates: vec![TaskSourceCandidateSnapshot {
                    external_id: "42".into(),
                    external_ref: "acme/widgets#42".into(),
                    url: "https://github.com/acme/widgets/pull/42".into(),
                    title: "Login".into(),
                    description: None,
                    status_name: "Draft".into(),
                    assignee_display: Some("octo-cat".into()),
                    updated_at: "1793000000000".into(),
                    issue_type_name: None,
                    epic_key: None,
                    epic_summary: None,
                    pull_request: Some(TaskSourcePullRequestFacts {
                        head_oid: None,
                        number: 42,
                        repository_owner: "acme".into(),
                        repository_name: "widgets".into(),
                        base_branch: "main".into(),
                        head: TaskBranchBinding {
                            repository_root: "/repository".into(),
                            name: "feature/login".into(),
                        },
                        draft: true,
                        opened_by: Some(termloop_core::PullRequestOpener {
                            login: "octo-cat".into(),
                            bot: false,
                            opened_at_epoch_ms: Some(1),
                        }),
                    }),
                }],
                truncated: false,
                landings: None,
                watched: None,
                changes: None,
                releases: None,
                opened: Vec::new(),
                opened_failure: None,
            })),
            20,
        )
        .unwrap();
        let view = core.task_source_view_by_id("pr-source").unwrap();
        assert!(protocol::validate_method_result(
            "taskSource.list",
            &json!({
                "sources": [],
                "pullRequestSources": [task_source_pull_request_view_json(&view)],
                "stateRevision": core.state_revision(),
                "observationSequence": view.observation_sequence,
            })
        ));
        let candidates = core
            .task_source_candidates("pr-source")
            .unwrap()
            .iter()
            .filter_map(task_source_pull_request_candidate_json)
            .collect::<Vec<_>>();
        assert_eq!(candidates.len(), 1);
        assert!(protocol::validate_method_result(
            "taskSource.candidateList",
            &json!({
                "sourceId": "pr-source",
                "candidates": [],
                "pullRequestCandidates": candidates,
                "lastSuccessfulAtEpochMs": view.last_successful_at_epoch_ms,
                "stateRevision": core.state_revision(),
                "observationSequence": view.observation_sequence,
            })
        ));
        // A publishing source adds both optional fields, still in shape.
        let generation = view.configuration.generation;
        core.update_pull_request_task_source(
            "pr-source",
            "PRs".into(),
            true,
            vec!["main".into(), "release/2.0".into()],
            "review",
            5,
            300,
            generation,
            core.state_revision(),
            30,
            Some(true),
            None,
        )
        .unwrap();
        let publishing = core.task_source_view_by_id("pr-source").unwrap();
        let publishing_json = task_source_pull_request_view_json(&publishing);
        assert_eq!(publishing_json["publishVerdicts"], true);
        assert!(publishing_json["verdictPublication"].is_object());
        assert!(protocol::validate_method_result(
            "taskSource.pullRequestUpdate",
            &json!({
                "source": publishing_json,
                "stateRevision": core.state_revision(),
            })
        ));
        // So does one that works for chosen developers only.
        core.update_pull_request_task_source(
            "pr-source",
            "PRs".into(),
            true,
            vec!["main".into()],
            "review",
            5,
            300,
            core.task_source_view_by_id("pr-source")
                .unwrap()
                .configuration
                .generation,
            core.state_revision(),
            40,
            None,
            Some(true),
        )
        .unwrap();
        let chosen =
            task_source_pull_request_view_json(&core.task_source_view_by_id("pr-source").unwrap());
        assert_eq!(chosen["onlyEnabledDevelopers"], true);
        assert!(protocol::validate_method_result(
            "taskSource.pullRequestUpdate",
            &json!({"source": chosen, "stateRevision": core.state_revision()})
        ));
        for method in ["developer.list", "playbook.runtime"] {
            let result = core
                .handle(method, json!({"projectId": project_id}))
                .unwrap();
            assert!(protocol::validate_method_result(method, &result));
        }
        // A pull-request source never fits the released Jira shape.
        assert!(!protocol::validate_method_result(
            "taskSource.list",
            &json!({
                "sources": [task_source_pull_request_view_json(&view)],
                "stateRevision": core.state_revision(),
                "observationSequence": view.observation_sequence,
            })
        ));
        drop(core);
        let _ = std::fs::remove_dir_all(root);
    }
}
