//! Which schema version a state is written with.
//!
//! A daemon ignores fields it does not know and drops them at its first write,
//! so one from before TermLoop Teams would silently delete what Teams stores.
//! State that holds anything such a daemon would lose or refuse is therefore
//! written as 68, which it answers with `UnsupportedSchema` and leaves alone.
//! All other state stays 67, so whoever never used Teams can still go back.
//! Both versions are one shape: this build reads either the same way, and a
//! state goes back to 67 once nothing of Teams is left in it.
//!
//! The next ordinary schema change is 69, for every state: set
//! `CURRENT_SCHEMA_VERSION` to 69, let the last migration arm take 67 and 68
//! as well, and delete the rest of this file, since a daemon that reads 69
//! knows all of it. 68 is never given another meaning.
//!
//! Every record below is taken apart by name, without `..`: a new field of one
//! does not compile until someone decides here whether an older daemon may see
//! a state that has it.

use super::CurrentState;
use termloop_domain::{
    ConfigurationVersion, IssueLink, IssueLinkProvider, McpToolName, PlaybookConfiguration,
    PlaybookDeterministicCheckKind, PlaybookDeterministicFallback, PlaybookEvaluationRecord,
    PlaybookHandDecision, PlaybookMilestone, PlaybookStepProgress, PlaybookStewardWakeReason,
    TaskSourceConfiguration, TaskSourceProvider,
};

/// What every state is migrated to, and written as when a daemon from before
/// Teams can read all of it.
pub(super) const CURRENT_SCHEMA_VERSION: u32 = 67;
/// The same schema, holding something such a daemon does not know.
pub(super) const TEAMS_SCHEMA_VERSION: u32 = 68;

pub(super) fn is_current(version: u32) -> bool {
    matches!(version, CURRENT_SCHEMA_VERSION | TEAMS_SCHEMA_VERSION)
}

/// The version `state` has to be written with.
pub(super) fn to_write(state: &CurrentState) -> u32 {
    if holds_teams_data(state) {
        TEAMS_SCHEMA_VERSION
    } else {
        CURRENT_SCHEMA_VERSION
    }
}

pub(super) fn holds_teams_data(state: &CurrentState) -> bool {
    let CurrentState {
        // A daemon from before Teams knows these and all they can hold.
        schema_version: _,
        agent_library: _,
        session_agent_profiles: _,
        revision: _,
        projects: _,
        tasks: _,
        task_branch_sets: _,
        task_archive_operations: _,
        task_archive_suspensions: _,
        session_archive_operations: _,
        session_relocation_operations: _,
        session_relocation_receipts: _,
        project_task_automation_configurations: _,
        provisioning_operations: _,
        managed_worktrees: _,
        cleanup_operations: _,
        cleanup_receipts: _,
        repair_operations: _,
        repair_receipts: _,
        stale_resolution_operations: _,
        stale_resolution_receipts: _,
        companion_messages: _,
        steward_configurations: _,
        steward_conversation_refs: _,
        tracker_configurations: _,
        run_configurations: _,
        workflow_configurations: _,
        workflow_executions: _,
        configuration_version_selections: _,
        run_setup_marks: _,
        last_agent_launch_selection: _,
        agent_accounts: _,
        keep_awake_preference: _,
        agent_fork_preference: _,
        agent_restart_preference: _,
        agent_plans: _,
        agent_conversation_readiness: _,
        sessions: _,
        deleted_sessions: _,
        // Of no use without an environment.
        runs_know_the_internet: _,
        // Never written.
        worker_configurations: _,
        pending_runs: _,
        // It knows these, but not everything they can hold.
        mcp_tool_description_overrides,
        issue_links,
        task_source_configurations,
        playbook_configurations,
        playbook_step_progress,
        playbook_evaluations,
        configuration_versions,
        // It knows nothing of these.
        task_landings,
        project_developers,
        pull_request_carrier_decisions,
        direct_merge_starts,
        direct_merge_absences,
        task_change_pull_requests,
        unmatched_change_pull_requests,
        pull_request_verdict_publications,
        project_run_environments,
        project_run_caches,
        shared_run_limits,
        environment_setups,
        step_helps,
        environment_automations,
        playbook_fixer_runs,
        playbook_action_runs,
        playbook_step_conversations,
        agent_work,
        workflow_assistant_conversations,
        requests,
        request_flows,
        project_change_histories,
        playbook_check_libraries,
        playbook_manual_moves,
        playbook_task_routes,
        playbook_pull_request_watches,
        team_agents,
        outside_tools,
        slack_links,
    } = state;
    !task_landings.is_empty()
        || !project_developers.is_empty()
        || !pull_request_carrier_decisions.is_empty()
        || !direct_merge_starts.is_empty()
        || !direct_merge_absences.is_empty()
        || !task_change_pull_requests.is_empty()
        || !unmatched_change_pull_requests.is_empty()
        || !pull_request_verdict_publications.is_empty()
        || !project_run_environments.is_empty()
        || !project_run_caches.is_empty()
        || shared_run_limits.is_some()
        || !environment_setups.is_empty()
        || !step_helps.is_empty()
        || !environment_automations.is_empty()
        || !playbook_fixer_runs.is_empty()
        || !playbook_action_runs.is_empty()
        || !playbook_step_conversations.is_empty()
        || !agent_work.is_empty()
        || !workflow_assistant_conversations.is_empty()
        || !requests.is_empty()
        || !request_flows.is_empty()
        || !project_change_histories.is_empty()
        || !playbook_check_libraries.is_empty()
        || !playbook_task_routes.is_empty()
        || !playbook_pull_request_watches.is_empty()
        || !team_agents.is_unused()
        || !outside_tools.is_unused()
        || !slack_links.is_empty()
        || playbook_manual_moves
            .iter()
            .any(|manual_move| is_attributed(&manual_move.decision))
        || mcp_tool_description_overrides
            .iter()
            .any(|entry| tool_is_new(entry.tool))
        || issue_links.iter().any(issue_link_is_new)
        || task_source_configurations.iter().any(task_source_is_new)
        || playbook_configurations.iter().any(playbook_is_new)
        || playbook_step_progress.iter().any(answer_is_new)
        || playbook_evaluations.iter().any(evaluation_is_new)
        || configuration_versions.iter().any(version_is_new)
}

/// A move by hand on the server's own connection, without a reason, is what
/// Desktop always did. It is recorded now, but what the record adds is shown
/// only by Teams, so it alone does not keep a Desktop user from going back.
fn is_attributed(decision: &PlaybookHandDecision) -> bool {
    *decision != PlaybookHandDecision::local()
}

/// A test counts the others, so that a new tool is decided on here.
fn tool_is_new(tool: McpToolName) -> bool {
    matches!(
        tool,
        McpToolName::PlaybookRunCommand
            | McpToolName::PlaybookChangeSubmit
            | McpToolName::WorkflowAssistantRead
            | McpToolName::WorkflowAssistantReply
            | McpToolName::RequestReply
            | McpToolName::RequestDefine
            | McpToolName::OutsideActionReport
            | McpToolName::ContainerHelpRead
            | McpToolName::ContainerProjectsRead
            | McpToolName::ContainerRunsRead
            | McpToolName::ContainerRunRead
            | McpToolName::ContainerTimelineRead
            | McpToolName::ContainerWarningsRead
            | McpToolName::ContainerHelpReply
            | McpToolName::EnvironmentCommand
            | McpToolName::EnvironmentSubmit
            | McpToolName::StepWaySubmit
    )
}

fn issue_link_is_new(link: &IssueLink) -> bool {
    let IssueLink {
        task_id: _,
        provider,
        external_ref: _,
        source_id: _,
        external_id: _,
        external_updated_at: _,
        url: _,
        sync_authority: _,
        head_oid,
        pull_request_closed_unmerged,
    } = link;
    let provider_is_new = match provider {
        IssueLinkProvider::Jira => false,
        IssueLinkProvider::PullRequest => true,
    };
    provider_is_new || head_oid.is_some() || *pull_request_closed_unmerged
}

fn task_source_is_new(source: &TaskSourceConfiguration) -> bool {
    let TaskSourceConfiguration {
        id: _,
        project_id: _,
        provider,
        name: _,
        enabled: _,
        generation: _,
        site_base_url: _,
        scope: _,
        boards: _,
        statuses: _,
        import_policy: _,
        auto_import_active_task_limit: _,
        refresh_interval_seconds: _,
        ignored_external_ids: _,
        branch_naming: _,
        tracked_branches,
        publish_verdicts,
        only_enabled_developers,
        created_at_epoch_ms: _,
        updated_at_epoch_ms: _,
    } = source;
    let provider_is_new = match provider {
        TaskSourceProvider::Jira => false,
        TaskSourceProvider::GithubPullRequests => true,
    };
    provider_is_new || !tracked_branches.is_empty() || *publish_verdicts || *only_enabled_developers
}

fn playbook_is_new(playbook: &PlaybookConfiguration) -> bool {
    let PlaybookConfiguration {
        project_id: _,
        revision: _,
        active_pipeline_name: _,
        milestones,
        saved_pipelines,
        active_hours: _,
        watches: _,
        max_step_entries,
        change_path,
        independent_lines,
        updated_at_epoch_ms: _,
    } = playbook;
    max_step_entries.is_some()
        || change_path.is_some()
        || independent_lines.is_some()
        || milestones
            .iter()
            .chain(
                saved_pipelines
                    .iter()
                    .flat_map(|pipeline| &pipeline.milestones),
            )
            .any(step_is_new)
}

fn step_is_new(step: &PlaybookMilestone) -> bool {
    let PlaybookMilestone {
        id: _,
        title: _,
        gate: _,
        routine_id: _,
        retry_delay_seconds: _,
        approver: _,
        deterministic_check,
        agent_report: _,
        rewind: _,
        restart_on_new_pull_request: _,
        keep_watching,
        evaluator_models: _,
        team_agent_id,
        fixer_team_agent_id,
        fixer_job,
        active_hours: _,
        steward_delivery: _,
        on_enter: _,
        check_id,
        on_yes,
        on_no,
        on_yes_actions,
        on_no_actions,
        trials,
    } = step;
    let check_is_new = deterministic_check
        .as_ref()
        .is_some_and(|check| match check.kind {
            PlaybookDeterministicCheckKind::PullRequestOpen
            | PlaybookDeterministicCheckKind::PullRequestChecksPassing
            | PlaybookDeterministicCheckKind::PullRequestMerged
            | PlaybookDeterministicCheckKind::BranchCommitted => false,
            PlaybookDeterministicCheckKind::ChangeReachedBranch => true,
        });
    check_is_new
        || *keep_watching
        || team_agent_id.is_some()
        || fixer_team_agent_id.is_some()
        || fixer_job.is_some()
        || check_id.is_some()
        || !on_yes.is_default()
        || !on_no.is_default()
        || !on_yes_actions.is_empty()
        || !on_no_actions.is_empty()
        || !trials.is_empty()
}

fn answer_is_new(answer: &PlaybookStepProgress) -> bool {
    let PlaybookStepProgress {
        task_id: _,
        milestone_id: _,
        routine_id: _,
        verdict: _,
        evidence: _,
        decided_at_epoch_ms: _,
        next_attempt_at_epoch_ms: _,
        evaluator: _,
        deterministic_fallback,
        rewind_count: _,
        pull_request_number: _,
        due_at_epoch_ms: _,
        steward_request: _,
        steward_request_count: _,
        waiting_on: _,
        waiting_since_epoch_ms: _,
        on_enter_sent_at_epoch_ms: _,
        backoff_delay_ms: _,
        reviewed_head_oid,
        hand_decision,
        reading_only,
        answered_for,
        technical_error,
    } = answer;
    let fallback_is_new = deterministic_fallback.is_some_and(|fallback| match fallback {
        PlaybookDeterministicFallback::NoTaskBranch
        | PlaybookDeterministicFallback::UnsupportedRepository
        | PlaybookDeterministicFallback::ProviderUnavailable
        | PlaybookDeterministicFallback::Unauthorized
        | PlaybookDeterministicFallback::Offline
        | PlaybookDeterministicFallback::RateLimited
        | PlaybookDeterministicFallback::Timeout
        | PlaybookDeterministicFallback::ProviderFailure
        | PlaybookDeterministicFallback::MultipleMatches
        | PlaybookDeterministicFallback::ChecksUnsupported
        | PlaybookDeterministicFallback::CommitsUnavailable => false,
        PlaybookDeterministicFallback::ChangeComparison => true,
    });
    fallback_is_new
        || reviewed_head_oid.is_some()
        || hand_decision.as_ref().is_some_and(is_attributed)
        || *reading_only
        || answered_for.is_some()
        || technical_error.is_some()
}

fn evaluation_is_new(evaluation: &PlaybookEvaluationRecord) -> bool {
    let PlaybookEvaluationRecord {
        id: _,
        project_id: _,
        task_id: _,
        task_title: _,
        milestone_id: _,
        milestone_title: _,
        source_session_id: _,
        source_name: _,
        session_id: _,
        agent_id: _,
        model: _,
        permission: _,
        started_at_epoch_ms: _,
        finished_at_epoch_ms: _,
        outcome: _,
        evidence: _,
        agent_report: _,
        criteria: _,
        pull_request_number: _,
        rewound_to: _,
        steward_wake,
        exit_taken,
        team_agent_id,
        commands,
        reading_only,
        trial,
    } = evaluation;
    let wake_is_new = steward_wake.is_some_and(|wake| match wake.reason {
        PlaybookStewardWakeReason::StepPassed
        | PlaybookStewardWakeReason::NewFinding
        | PlaybookStewardWakeReason::EvidenceChanged
        | PlaybookStewardWakeReason::StillPending
        | PlaybookStewardWakeReason::DueReached
        | PlaybookStewardWakeReason::EveryCheck
        | PlaybookStewardWakeReason::AlreadyHandled
        | PlaybookStewardWakeReason::ProposalPending
        | PlaybookStewardWakeReason::ActionHandlingOff
        | PlaybookStewardWakeReason::FindingQueueFull
        | PlaybookStewardWakeReason::WaitingOnChanged
        | PlaybookStewardWakeReason::VerdictChanged
        | PlaybookStewardWakeReason::Stalled
        | PlaybookStewardWakeReason::Unchanged => false,
        PlaybookStewardWakeReason::ExitTaken => true,
    });
    wake_is_new
        || exit_taken.is_some()
        || team_agent_id.is_some()
        || commands.is_some()
        || *reading_only
        || *trial
}

fn version_is_new(version: &ConfigurationVersion) -> bool {
    let ConfigurationVersion {
        id: _,
        project_id: _,
        target: _,
        sequence: _,
        // The active one says what its configuration says; one that is not
        // active is kept only with `in_history`.
        content: _,
        summary: _,
        source_session_id: _,
        created_at_epoch_ms: _,
        applied_by,
        also_changed,
        in_history,
    } = version;
    applied_by.is_some() || !also_changed.is_empty() || *in_history
}
