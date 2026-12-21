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
        )?;
        let view = core.task_source_view_by_id(&mutation.source.id)?;
        (mutation, view)
    };
    super::task_source::publish(state, mutation.state_revision, view.observation_sequence).await;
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
        )?;
        let view = core.task_source_view_by_id(&mutation.source.id)?;
        (mutation, view)
    };
    super::task_source::publish(state, mutation.state_revision, view.observation_sequence).await;
    Ok(json!({
        "source": task_source_pull_request_view_json(&view),
        "stateRevision": mutation.state_revision,
    }))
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
            TaskSourceRefreshOutcome::Observed(TaskSourceObservation {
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
                        author: Some("octo-cat".into()),
                    }),
                }],
                truncated: false,
                landings: None,
            }),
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
