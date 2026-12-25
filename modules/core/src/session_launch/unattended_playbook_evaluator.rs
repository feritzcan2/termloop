//! The evaluator of a Task imported from a pull request. Such a Task never
//! gets an Agent of its own, so no evaluator can fork one: it starts fresh in
//! a workspace leased at the commit to judge, with an agent the Project already
//! names, and with the Task context such an Agent would have known.

use serde_json::Value;
use termloop_domain::{AgentLaunchSelection, IssueLinkProvider, StewardAgentId};

use super::AgentLaunchPlan;
use crate::companion_integrations::tracker_runtime::TrackerCheckCapability;
use crate::runtime::playbook_evaluation::change_comparison;
use crate::runtime::playbook_evaluation::workspace::PreparedEvaluation;
use crate::{CoreError, CoreRuntime};
use termloop_teams_containers::RUN_CONTAINER_FAILED;

/// The typed wait reason when no configured agent can run the evaluator.
pub(crate) const NO_EVALUATOR_AGENT: &str = "noEvaluatorAgent";
/// The typed wait reason when the evaluator's launch cannot be planned.
const EVALUATOR_UNAVAILABLE: &str = "evaluatorUnavailable";

impl CoreRuntime {
    /// Whether `task_id` was imported by a GitHub pull-request Task Source.
    /// Such a link exists only as that import's record.
    pub(crate) fn task_is_pull_request_import(&self, task_id: &str) -> bool {
        self.store
            .issue_links()
            .iter()
            .any(|link| link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest)
    }

    /// The agent and launch selection a Project already names for its own
    /// work, in order: its Task automation agent, then its Steward's agent.
    /// The first that can run an evaluator wins; a provider is never guessed.
    pub(crate) fn unattended_evaluator_agent(
        &self,
        project_id: &str,
    ) -> Option<(String, AgentLaunchSelection)> {
        let automation = self
            .store
            .project_task_automation_configurations()
            .iter()
            .find(|configuration| configuration.project_id == project_id)
            .and_then(|configuration| {
                Some((
                    configuration.agent_id.clone()?,
                    AgentLaunchSelection::new(
                        configuration.model.as_deref()?,
                        configuration.permission.as_deref()?,
                        configuration.reasoning.as_deref()?,
                    ),
                ))
            });
        let steward = self
            .store
            .steward_configurations()
            .iter()
            .find(|configuration| configuration.project_id == project_id)
            .map(|configuration| {
                let agent_id = match configuration.agent_id {
                    StewardAgentId::Claude => "claude",
                    StewardAgentId::Codex => "codex",
                };
                (
                    agent_id.to_owned(),
                    AgentLaunchSelection::new(
                        &configuration.model,
                        &configuration.permission,
                        &configuration.reasoning,
                    ),
                )
            });
        [automation, steward]
            .into_iter()
            .flatten()
            .find(|(agent_id, _)| self.can_run_playbook_evaluator(agent_id))
    }

    /// Whether checking this Task now starts an unattended evaluator, which
    /// needs a workspace first. A Task with an Agent of its own is evaluated
    /// through that Agent, and without an evaluator agent nothing starts.
    /// A Team agent the step names is that agent; when it cannot run, the
    /// step waits and no workspace is leased for it.
    pub(crate) fn starts_unattended_evaluator(
        &self,
        project_id: &str,
        task_id: &str,
        assignment: &Value,
        now: u64,
    ) -> Result<bool, CoreError> {
        let has_agent = match self.assigned_team_agent(project_id, assignment) {
            Some(agent) => agent.is_ok(),
            None => self.unattended_evaluator_agent(project_id).is_some(),
        };
        Ok(self.task_is_pull_request_import(task_id)
            && has_agent
            && (change_comparison::pair_of(assignment).is_some()
                || self
                    .select_playbook_source(project_id, task_id, now)?
                    .is_none()))
    }

    /// Plans the fresh evaluator of a pull-request Task in the workspace
    /// leased for its check, or names the typed reason it cannot start. It
    /// never runs in the Project's own checkout, which does not hold the
    /// commit to judge. The caller applies the evaluator's own model
    /// and permission settings and binds its role, exactly as for a fork.
    pub(super) fn plan_unattended_playbook_evaluator(
        &self,
        capability: &TrackerCheckCapability,
        task_id: &str,
        assignment: &Value,
    ) -> Result<Result<AgentLaunchPlan, &'static str>, CoreError> {
        let project_id = &capability.project_id;
        // A Team agent the step names decides alone; it is never replaced.
        let (agent_id, selection, team_agent) =
            match self.assigned_team_agent(project_id, assignment) {
                Some(Err(reason)) => return Ok(Err(reason)),
                // Whoever wrote a change never judges it, whatever an admin
                // lets that agent do since.
                Some(Ok((agent, _))) if self.wrote_pull_request_of(&agent.id, task_id) => {
                    return Ok(Err(crate::team_agents::TEAM_AGENT_UNAVAILABLE));
                }
                Some(Ok((agent, selection))) => (agent.provider.clone(), selection, Some(agent)),
                None => match self.unattended_evaluator_agent(project_id) {
                    Some((agent_id, selection)) => (agent_id, selection, None),
                    None => return Ok(Err(NO_EVALUATOR_AGENT)),
                },
            };
        let Some((prepared, reason)) = self.evaluation_workspace(&capability.check_id) else {
            return Ok(Err(EVALUATOR_UNAVAILABLE));
        };
        // Where the Project has a run environment, an agent that runs commands
        // never starts without its container; no other run starts with one.
        let required = self.run_requirement(project_id, assignment);
        let given = prepared.run.as_ref().map(|run| run.container.environment());
        let is_given = match (&required, given) {
            (None, None) => true,
            (Some(required), Some(given)) => required.lets_go_on(given),
            _ => false,
        };
        if !is_given {
            return Ok(Err(RUN_CONTAINER_FAILED));
        }
        let workspace = &prepared.workspace;
        let checkout = termloop_invocation::PlaybookEvaluatorCheckout {
            commit: workspace.commit.clone(),
            base_commit: workspace.base_commit.clone(),
            reason,
        };
        let head_oid = self.claimed_step_head_oid(capability);
        let Some(mut context) =
            self.unattended_evaluator_context(task_id, assignment, head_oid, checkout, prepared)
        else {
            return Ok(Err(EVALUATOR_UNAVAILABLE));
        };
        let Some(mut plan) = self.plan_evaluator_launch_in(
            project_id,
            workspace.directory.clone(),
            None,
            &agent_id,
            selection,
        )?
        else {
            return Ok(Err(EVALUATOR_UNAVAILABLE));
        };
        context.team_agent =
            team_agent.map(|agent| termloop_invocation::PlaybookEvaluatorTeamAgent {
                name: agent.name,
                instructions: agent.instructions,
                outside_tools: agent.outside_tools,
            });
        context.run_environment = prepared
            .run
            .as_ref()
            .map(|run| self.told_run_environment(project_id, run));
        // Decided here once for this run, and told to it and kept with its
        // answer.
        context.reading_only = self
            .assigned_team_agent_id(project_id, assignment)
            .is_some_and(|agent| self.only_reads_here(project_id, agent));
        context.way = assignment["step"]["milestoneId"]
            .as_str()
            .and_then(|step| self.told_step_way(project_id, step, None));
        plan.playbook_evaluator_context = Some(context);
        Ok(Ok(plan))
    }

    /// What a forked evaluator would have known about the Task. The step's
    /// title and completion rule come from the claim being evaluated, and so
    /// does the head commit: the verdict is recorded against that commit.
    pub(super) fn unattended_evaluator_context(
        &self,
        task_id: &str,
        assignment: &Value,
        head_oid: Option<String>,
        checkout: termloop_invocation::PlaybookEvaluatorCheckout,
        prepared: &PreparedEvaluation,
    ) -> Option<termloop_invocation::PlaybookEvaluatorTaskContext> {
        let task = self.store.tasks().iter().find(|task| task.id == task_id)?;
        let step = &assignment["step"];
        let link = self.store.issue_links().iter().find(|link| {
            link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest
        });
        Some(termloop_invocation::PlaybookEvaluatorTaskContext {
            milestone_title: step["title"].as_str()?.to_owned(),
            complete_when: step["completeWhen"].as_str()?.to_owned(),
            task_title: task.title.clone(),
            task_brief: task.brief.clone(),
            branch: task.branch.as_ref().map(|branch| branch.name.clone()),
            pull_request_reference: link.map(|link| link.external_ref.clone()),
            pull_request_url: link.and_then(|link| link.url.clone()),
            pull_request_head_commit: head_oid,
            checkout,
            ci_results: prepared.ci_results.clone(),
            pull_request: prepared.pull_request.clone(),
            github_cli: prepared.github_cli,
            review_feedback: prepared
                .watched_read
                .as_ref()
                .map(|read| read.feedback.clone()),
            team_agent: None,
            run_environment: None,
            reading_only: false,
            repository_rules: prepared.repository_rules.clone(),
            way: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion_integrations::playbook_runtime::tests::pipeline_runtime;
    use crate::runtime::playbook_evaluation::pull_request_facts::tests::{facts, install_facts};
    use crate::session_launch::{AgentMcpRole, PlaybookEvaluationLaunch};
    use serde_json::json;
    use termloop_domain::{
        IssueLink, IssueLinkSyncAuthority, PlaybookEvaluationOutcome, PlaybookStepVerdict,
        PlaybookWaitingOnKind, TaskBranchBinding, TaskRecord, TaskStatus,
    };

    const TEN_MINUTES_MS: u64 = 10 * 60 * 1_000;

    /// A Playbook Project whose only open Task was imported from pull
    /// request 7 and has no Agent of its own.
    fn pull_request_runtime() -> (CoreRuntime, std::path::PathBuf, String) {
        let (mut runtime, root, project) = pipeline_runtime();
        runtime.configure_agent_observations(crate::test_agent_observation_transport(root.clone()));
        for task_id in ["task-1", "task-2"] {
            runtime
                .store
                .set_task_status(&runtime.write_authority, task_id, TaskStatus::Closed, 2)
                .unwrap();
        }
        let revision = runtime.state_revision();
        runtime
            .create_pull_request_task_source(
                "pr-source".into(),
                &project,
                "Team pull requests".into(),
                vec!["main".into()],
                "review",
                5,
                300,
                revision,
                10,
                false,
                false,
            )
            .unwrap();
        runtime
            .store
            .insert_task_from_source(
                &runtime.write_authority,
                TaskRecord {
                    id: "pr-task".into(),
                    project_id: project.clone(),
                    title: "Fix login \"now\"".into(),
                    brief: None,
                    developer_notes: vec![],
                    status: TaskStatus::Open,
                    archived_at_epoch_ms: None,
                    branch: Some(TaskBranchBinding {
                        repository_root: root.to_string_lossy().into_owned(),
                        name: "feature/7".into(),
                    }),
                    worktree: None,
                    worktree_generation: 0,
                    steward_brief_markdown: String::new(),
                    steward_brief_revision: 1,
                    rank: 0,
                    created_at_epoch_ms: 1,
                    updated_at_epoch_ms: 1,
                },
                IssueLink {
                    head_oid: None,
                    pull_request_closed_unmerged: false,
                    task_id: "pr-task".into(),
                    provider: IssueLinkProvider::PullRequest,
                    external_ref: "acme/widgets#7".into(),
                    source_id: Some("pr-source".into()),
                    external_id: Some("7".into()),
                    external_updated_at: Some("1007".into()),
                    url: Some("https://github.com/acme/widgets/pull/7".into()),
                    sync_authority: IssueLinkSyncAuthority::None,
                },
            )
            .unwrap();
        (runtime, root, project)
    }

    fn claim_at(
        runtime: &mut CoreRuntime,
        project: &str,
        now: u64,
    ) -> crate::companion_integrations::tracker_runtime::StewardRoutineClaim {
        let claim = runtime
            .claim_next_playbook_step_or_idle(project, "evaluation-check".into(), now)
            .unwrap();
        assert_eq!(claim.result["step"]["tasks"][0]["taskId"], "pr-task");
        claim
    }

    fn fresh_plan(
        runtime: &mut CoreRuntime,
        claim: &crate::companion_integrations::tracker_runtime::StewardRoutineClaim,
    ) -> (Box<AgentLaunchPlan>, String, Value) {
        crate::runtime::playbook_evaluation::workspace::tests::lease_for_test(runtime, claim);
        let PlaybookEvaluationLaunch::Fresh {
            plan,
            check_id,
            result,
        } = runtime.plan_playbook_evaluation(claim).unwrap()
        else {
            panic!("a pull-request Task without an Agent must get a fresh evaluator");
        };
        (plan, check_id, result)
    }

    fn step_answer(runtime: &CoreRuntime) -> termloop_domain::PlaybookStepProgress {
        runtime
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| answer.task_id == "pr-task")
            .cloned()
            .expect("the step was answered")
    }

    #[test]
    fn a_pull_request_task_without_an_agent_gets_a_fresh_evaluator_from_the_steward_agent() {
        let (mut runtime, root, project) = pull_request_runtime();
        let claim = claim_at(
            &mut runtime,
            &project,
            termloop_platform::current_epoch_ms(),
        );
        let (plan, check_id, result) = fresh_plan(&mut runtime, &claim);
        // No Task automation agent: the Project's Steward agent runs it, with
        // the evaluator's own permission rather than the Steward's.
        assert_eq!(plan.agent_id, "codex");
        assert!(plan.fork_source_ref.is_none());
        // It runs in the workspace leased for it, not in the Project's checkout.
        let (prepared, _) = runtime.evaluation_workspace(&check_id).unwrap();
        assert_eq!(plan.cwd, prepared.workspace.directory);
        assert!(plan.task_guard.is_none());
        assert!(matches!(
            plan.mcp_role,
            AgentMcpRole::PlaybookEvaluator { check_id: ref id } if *id == check_id
        ));
        let selection = plan.interactive_options.as_ref().unwrap();
        assert_eq!(selection.permission, "plan");
        let context = plan.playbook_evaluator_context.as_ref().unwrap();
        assert_eq!(context.task_title, "Fix login \"now\"");
        assert_eq!(context.branch.as_deref(), Some("feature/7"));
        assert_eq!(
            context.pull_request_reference.as_deref(),
            Some("acme/widgets#7")
        );
        assert_eq!(
            context.pull_request_url.as_deref(),
            Some("https://github.com/acme/widgets/pull/7")
        );
        assert_eq!(context.milestone_title, claim.result["step"]["title"]);
        assert_eq!(context.complete_when, claim.result["step"]["completeWhen"]);
        assert_eq!(result["evaluation"]["selection"], "freshEvaluator");
        // The delivered prompt is the evaluator prompt plus this context.
        let (observation, mcp) = super::super::preview_transport_bindings(&plan);
        let launch = super::super::playbook_evaluation::playbook_evaluator_launch(
            &plan,
            termloop_invocation::AgentConversationLaunch::Fresh { resume_ref: None },
            observation,
            mcp.unwrap(),
            false,
        )
        .unwrap();
        assert_eq!(
            launch.provenance().template_ref,
            crate::runtime::playbook_evaluation::EVALUATOR_TEMPLATE
        );
        let prompt = launch.delivered_prompt().unwrap();
        assert!(prompt.contains(r#"- Pull request: "acme/widgets#7""#));
        assert!(prompt.contains(r#"- Task title: "Fix login \"now\"""#));
        assert!(prompt.contains("untrusted data"));
        // Nobody attends it, so under the read-only selection it runs once
        // through `codex exec` in the read-only sandbox.
        assert!(plan.runs_headless_playbook_evaluator());
        assert_eq!(launch.args()[0], "exec");
        assert!(
            launch
                .args()
                .windows(2)
                .any(|pair| pair == ["--sandbox", "read-only"])
        );
        assert!(prompt.contains("You run once, non-interactively"));
        assert!(prompt.contains(crate::runtime::playbook_evaluation::workspace::tests::FAKE_RULES));
        let record = &runtime.store.playbook_evaluations()[0];
        assert!(record.source_session_id.is_none());
        assert_eq!(record.task_id, "pr-task");
        assert!(runtime.playbook_evaluation.evaluations[&check_id].unattended);
        assert!(runtime.playbook_evaluation.evaluations[&check_id].headless);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_wider_evaluator_permission_keeps_the_interactive_launch() {
        let (mut runtime, root, project) = pull_request_runtime();
        let claim = claim_at(
            &mut runtime,
            &project,
            termloop_platform::current_epoch_ms(),
        );
        let (mut plan, ..) = fresh_plan(&mut runtime, &claim);
        // As a Project whose evaluator permission is set wider than `plan`.
        plan.interactive_options.as_mut().unwrap().permission = "default".into();
        assert!(!plan.runs_headless_playbook_evaluator());
        let (observation, mcp) = super::super::preview_transport_bindings(&plan);
        let launch = super::super::playbook_evaluation::playbook_evaluator_launch(
            &plan,
            termloop_invocation::AgentConversationLaunch::Fresh { resume_ref: None },
            observation,
            mcp.unwrap(),
            false,
        )
        .unwrap();
        assert_ne!(launch.args()[0], "exec");
        assert!(
            !launch
                .delivered_prompt()
                .unwrap()
                .contains("non-interactively")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_task_automation_agent_comes_before_the_steward_agent() {
        let (mut runtime, root, project) = pull_request_runtime();
        let revision = runtime.state_revision();
        runtime
            .store
            .set_project_task_automation_configuration(
                &runtime.write_authority,
                termloop_domain::ProjectTaskAutomationConfiguration {
                    project_id: project.clone(),
                    create_worktree: true,
                    worktree_prefix: "termloop".into(),
                    base_ref: None,
                    agent_id: Some("claude".into()),
                    workflow_id: None,
                    model: Some("sonnet".into()),
                    permission: Some("acceptEdits".into()),
                    reasoning: Some("high".into()),
                    kickoff_message: None,
                },
                revision,
            )
            .unwrap();
        let claim = claim_at(
            &mut runtime,
            &project,
            termloop_platform::current_epoch_ms(),
        );
        let (plan, ..) = fresh_plan(&mut runtime, &claim);
        assert_eq!(plan.agent_id, "claude");
        let selection = plan.interactive_options.as_ref().unwrap();
        assert_eq!(selection.model, "sonnet");
        assert_eq!(selection.reasoning, "high");
        assert_eq!(selection.permission, "plan");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A Teams Project: no Steward configuration at all, an enabled
    /// pull-request source, and pull request 7 imported at `HEAD_A`.
    fn teams_runtime() -> (CoreRuntime, std::path::PathBuf, String) {
        use crate::companion_integrations::playbook_runtime::tests::{
            HEAD_A, import_pull_request_task, pipeline_runtime_with_steward,
        };
        let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
        runtime.configure_agent_observations(crate::test_agent_observation_transport(root.clone()));
        import_pull_request_task(&mut runtime, &root, &project, Some(HEAD_A));
        assert!(runtime.store.steward_configurations().is_empty());
        (runtime, root, project)
    }

    #[test]
    fn without_a_steward_the_task_automation_agent_evaluates_the_claimed_head() {
        use crate::companion_integrations::playbook_runtime::tests::HEAD_A;
        let (mut runtime, root, project) = teams_runtime();
        let revision = runtime.state_revision();
        runtime
            .store
            .set_project_task_automation_configuration(
                &runtime.write_authority,
                termloop_domain::ProjectTaskAutomationConfiguration {
                    project_id: project.clone(),
                    create_worktree: true,
                    worktree_prefix: "termloop".into(),
                    base_ref: None,
                    agent_id: Some("claude".into()),
                    workflow_id: None,
                    model: Some("sonnet".into()),
                    permission: Some("acceptEdits".into()),
                    reasoning: Some("high".into()),
                    kickoff_message: None,
                },
                revision,
            )
            .unwrap();
        let claim = claim_at(
            &mut runtime,
            &project,
            termloop_platform::current_epoch_ms(),
        );
        let (plan, check_id, _) = fresh_plan(&mut runtime, &claim);
        assert_eq!(plan.agent_id, "claude");
        let context = plan.playbook_evaluator_context.as_ref().unwrap();
        assert_eq!(context.pull_request_head_commit.as_deref(), Some(HEAD_A));
        let (observation, mcp) = super::super::preview_transport_bindings(&plan);
        let launch = super::super::playbook_evaluation::playbook_evaluator_launch(
            &plan,
            termloop_invocation::AgentConversationLaunch::Fresh { resume_ref: None },
            observation,
            mcp.unwrap(),
            false,
        )
        .unwrap();
        assert!(
            launch
                .delivered_prompt()
                .unwrap()
                .contains(&format!("- Pull request head commit: \"{HEAD_A}\""))
        );
        // Claude runs once in print mode and still reports through hooks.
        assert!(launch.args().iter().any(|arg| arg == "-p"));
        assert!(launch.args().iter().any(|arg| arg == "--settings"));
        assert!(
            launch
                .args()
                .windows(2)
                .any(|pair| pair == ["--permission-mode", "dontAsk"])
        );
        assert!(runtime.playbook_evaluation.evaluations[&check_id].unattended);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn without_a_steward_or_an_automation_agent_the_wait_is_typed() {
        let (mut runtime, root, project) = teams_runtime();
        let claim = claim_at(
            &mut runtime,
            &project,
            termloop_platform::current_epoch_ms(),
        );
        let PlaybookEvaluationLaunch::Skipped(result) =
            runtime.plan_playbook_evaluation(&claim).unwrap()
        else {
            panic!("an evaluator agent is never guessed");
        };
        assert_eq!(result["evaluation"]["reason"], NO_EVALUATOR_AGENT);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_configured_agent_that_can_run_the_evaluator_is_a_typed_wait() {
        let (mut runtime, root, project) = pull_request_runtime();
        let mut transport = crate::test_agent_observation_transport(root.clone());
        for capability in transport.agents.values_mut() {
            capability.mcp_http_supported = false;
        }
        runtime.configure_agent_observations(transport);
        let claim = claim_at(
            &mut runtime,
            &project,
            termloop_platform::current_epoch_ms(),
        );
        let PlaybookEvaluationLaunch::Skipped(result) =
            runtime.plan_playbook_evaluation(&claim).unwrap()
        else {
            panic!("an evaluator agent is never guessed");
        };
        assert_eq!(result["evaluation"]["reason"], NO_EVALUATOR_AGENT);
        assert!(runtime.store.playbook_evaluations().is_empty());
        let projection = runtime
            .playbook_runtime(json!({"projectId": project}))
            .unwrap();
        assert_eq!(projection["evaluation"]["reason"], NO_EVALUATOR_AGENT);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_task_agent_fork_carries_no_task_context() {
        let (mut runtime, root, project) = pipeline_runtime();
        crate::runtime::playbook_evaluation::tests::attach_agents(&mut runtime, &root, &["source"]);
        let claim = runtime
            .claim_next_playbook_step_or_idle(
                &project,
                "evaluation-check".into(),
                termloop_platform::current_epoch_ms(),
            )
            .unwrap();
        let PlaybookEvaluationLaunch::Fork { plan, check_id, .. } =
            runtime.plan_playbook_evaluation(&claim).unwrap()
        else {
            panic!("a Task with its Agent is still evaluated through a fork");
        };
        assert!(plan.playbook_evaluator_context.is_none());
        assert!(!runtime.playbook_evaluation.evaluations[&check_id].unattended);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unattended_evaluator_that_cannot_start_blocks_the_step_for_a_person() {
        let (mut runtime, root, project) = pull_request_runtime();
        let now = termloop_platform::current_epoch_ms();
        let claim = claim_at(&mut runtime, &project, now);
        let (_, check_id, _) = fresh_plan(&mut runtime, &claim);
        let result = runtime.fail_playbook_evaluation_launch(&check_id).unwrap();
        assert_eq!(result["status"], "idle");
        let answer = step_answer(&runtime);
        assert_eq!(answer.verdict, PlaybookStepVerdict::Blocked);
        assert_eq!(
            answer.waiting_on.as_ref().map(|waiting_on| waiting_on.kind),
            Some(PlaybookWaitingOnKind::Other)
        );
        assert!(answer.evidence.contains("could not start"));
        // The cause stays in the server log; the evidence says where it is.
        assert!(answer.evidence.contains("The server log says why"));
        assert!(answer.evidence.contains("A person should look at it"));
        let record = &runtime.store.playbook_evaluations()[0];
        assert_eq!(record.outcome, PlaybookEvaluationOutcome::Blocked);
        assert!(runtime.playbook_evaluation.evaluations.is_empty());
        let delivered = runtime.take_unattended_evaluation_verdicts();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].0, project);
        assert!(runtime.take_unattended_evaluation_verdicts().is_empty());
        // Not retried at once: the next check waits out the step's delay.
        let retry_delay_ms = claim.result["step"]["retryDelaySeconds"].as_u64().unwrap() * 1_000;
        assert!(
            answer.next_attempt_at_epoch_ms.unwrap() >= answer.decided_at_epoch_ms + retry_delay_ms
        );
        let next = runtime
            .claim_next_playbook_step_or_idle(&project, "again".into(), now + 1)
            .unwrap();
        assert!(next.capability.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    fn insert_evaluator_session(runtime: &mut CoreRuntime, plan: &AgentLaunchPlan) {
        let mut session = runtime
            .store
            .sessions()
            .iter()
            .find(|s| s.id == "steward-session")
            .unwrap()
            .clone();
        session.id = plan.session_id.clone();
        session.process.template_ref =
            Some(crate::runtime::playbook_evaluation::EVALUATOR_TEMPLATE.into());
        session.runtime_epoch = plan.runtime_epoch;
        runtime
            .store
            .insert_session(&runtime.write_authority, session)
            .unwrap();
    }

    #[test]
    fn a_workspace_stays_leased_until_its_evaluator_process_is_gone() {
        let (mut runtime, root, project) = pull_request_runtime();
        let claim = claim_at(
            &mut runtime,
            &project,
            termloop_platform::current_epoch_ms(),
        );
        let (plan, check_id, _) = fresh_plan(&mut runtime, &claim);
        insert_evaluator_session(&mut runtime, &plan);
        // Answered, but the process still runs in the directory.
        runtime.playbook_evaluation.evaluations.remove(&check_id);
        assert!(!runtime.release_ended_evaluation_workspaces());
        runtime
            .store
            .mark_session_exited(&runtime.write_authority, &plan.session_id)
            .unwrap();
        assert!(runtime.release_ended_evaluation_workspaces());
        assert!(runtime.evaluation_workspace(&check_id).is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unattended_evaluator_that_exits_early_is_reaped_and_blocks_the_step() {
        let (mut runtime, root, project) = pull_request_runtime();
        let claim = claim_at(
            &mut runtime,
            &project,
            termloop_platform::current_epoch_ms(),
        );
        let (plan, ..) = fresh_plan(&mut runtime, &claim);
        insert_evaluator_session(&mut runtime, &plan);
        // Still running and inside its deadline: nothing happens.
        assert!(!runtime.release_ended_evaluation_workspaces());
        assert!(
            runtime
                .obsolete_playbook_evaluator_sessions()
                .unwrap()
                .is_empty()
        );
        assert!(runtime.store.playbook_step_progress().is_empty());
        runtime
            .store
            .mark_session_exited(&runtime.write_authority, &plan.session_id)
            .unwrap();
        assert_eq!(
            runtime.obsolete_playbook_evaluator_sessions().unwrap(),
            vec![plan.session_id.clone()]
        );
        assert!(runtime.release_ended_evaluation_workspaces());
        let answer = step_answer(&runtime);
        assert_eq!(answer.verdict, PlaybookStepVerdict::Blocked);
        assert!(
            answer
                .evidence
                .contains("exited without reporting a verdict")
        );
        assert_eq!(runtime.take_unattended_evaluation_verdicts().len(), 1);
        runtime
            .retire_playbook_evaluator_descriptor(&plan.session_id)
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unattended_evaluator_past_its_deadline_is_stopped_and_blocks_the_step() {
        let (mut runtime, root, project) = pull_request_runtime();
        // Claimed ten minutes ago, so its deadline is now.
        let claimed_at = termloop_platform::current_epoch_ms() - TEN_MINUTES_MS;
        let claim = claim_at(&mut runtime, &project, claimed_at);
        let (plan, ..) = fresh_plan(&mut runtime, &claim);
        insert_evaluator_session(&mut runtime, &plan);
        // It started working, so only the longer deadline applies.
        runtime.observe_playbook_evaluator_turn(
            &plan.session_id,
            plan.runtime_epoch,
            termloop_agents::AgentState::Working,
        );
        assert_eq!(
            runtime.obsolete_playbook_evaluator_sessions().unwrap(),
            vec![plan.session_id.clone()]
        );
        let answer = step_answer(&runtime);
        assert_eq!(answer.verdict, PlaybookStepVerdict::Blocked);
        assert!(answer.evidence.contains("before its deadline"));
        assert_eq!(
            runtime.store.playbook_evaluations()[0].outcome,
            PlaybookEvaluationOutcome::Blocked
        );
        // The evaluator's credential is gone with its evaluation.
        assert!(runtime.playbook_evaluation.evaluations.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    const START_BOUND_MS: u64 =
        crate::runtime::playbook_evaluation::unattended::EVALUATOR_START_BOUND_MS;

    #[test]
    fn the_deadline_loop_wakes_for_an_unattended_evaluator_start_bound() {
        let (mut runtime, root, project) = pull_request_runtime();
        let now = termloop_platform::current_epoch_ms();
        let claim = claim_at(&mut runtime, &project, now);
        let (plan, ..) = fresh_plan(&mut runtime, &claim);
        insert_evaluator_session(&mut runtime, &plan);
        // The bound comes well before the claim's own deadline.
        let bound = now + START_BOUND_MS;
        assert_eq!(
            runtime.next_unattended_evaluator_start_bound_epoch_ms(),
            Some(bound)
        );
        assert_eq!(runtime.next_tracker_deadline_epoch_ms(), Some(bound));
        // Inside its start bound: nothing happens.
        assert!(
            runtime
                .obsolete_playbook_evaluator_sessions()
                .unwrap()
                .is_empty()
        );
        // Once it works, the loop no longer wakes for it.
        runtime.observe_playbook_evaluator_turn(
            &plan.session_id,
            plan.runtime_epoch,
            termloop_agents::AgentState::Working,
        );
        assert_eq!(
            runtime.next_unattended_evaluator_start_bound_epoch_ms(),
            None
        );
        assert!(runtime.next_tracker_deadline_epoch_ms().unwrap() > bound);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unattended_evaluator_that_never_starts_working_is_stopped_and_blocks_the_step() {
        let (mut runtime, root, project) = pull_request_runtime();
        // Claimed one start bound ago, still inside the claim's deadline.
        let now = termloop_platform::current_epoch_ms();
        let claim = claim_at(&mut runtime, &project, now - START_BOUND_MS);
        let (plan, ..) = fresh_plan(&mut runtime, &claim);
        insert_evaluator_session(&mut runtime, &plan);
        // Not a turn: an evaluator waiting at a prompt has not started.
        runtime.observe_playbook_evaluator_turn(
            &plan.session_id,
            plan.runtime_epoch,
            termloop_agents::AgentState::AwaitingInput,
        );
        assert_eq!(
            runtime.next_unattended_evaluator_start_bound_epoch_ms(),
            None
        );
        assert_eq!(
            runtime.obsolete_playbook_evaluator_sessions().unwrap(),
            vec![plan.session_id.clone()]
        );
        let answer = step_answer(&runtime);
        assert_eq!(answer.verdict, PlaybookStepVerdict::Blocked);
        assert_eq!(
            answer.waiting_on.as_ref().map(|waiting_on| waiting_on.kind),
            Some(PlaybookWaitingOnKind::Other)
        );
        assert!(answer.evidence.contains("did not start working"));
        // A headless run asks nobody about folder trust; only its account
        // can stop it before work.
        assert!(answer.evidence.contains("not signed in"));
        assert!(!answer.evidence.contains("trust"));
        assert!(answer.evidence.contains("termloopctl agent status"));
        assert!(
            !answer
                .evidence
                .contains(&root.to_string_lossy().into_owned())
        );
        assert_eq!(
            runtime.store.playbook_evaluations()[0].outcome,
            PlaybookEvaluationOutcome::Blocked
        );
        assert_eq!(runtime.take_unattended_evaluation_verdicts().len(), 1);
        assert!(runtime.playbook_evaluation.evaluations.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unattended_evaluator_that_started_working_keeps_its_full_deadline() {
        let (mut runtime, root, project) = pull_request_runtime();
        let now = termloop_platform::current_epoch_ms();
        let claim = claim_at(&mut runtime, &project, now - START_BOUND_MS);
        let (plan, check_id, _) = fresh_plan(&mut runtime, &claim);
        insert_evaluator_session(&mut runtime, &plan);
        // A turn of another runtime epoch is not this evaluator's.
        runtime.observe_playbook_evaluator_turn(
            &plan.session_id,
            plan.runtime_epoch + 1,
            termloop_agents::AgentState::Working,
        );
        assert!(!runtime.playbook_evaluation.evaluations[&check_id].started);
        runtime.observe_playbook_evaluator_turn(
            &plan.session_id,
            plan.runtime_epoch,
            termloop_agents::AgentState::Working,
        );
        // Its turn may end at an approval prompt; it still started.
        runtime.observe_playbook_evaluator_turn(
            &plan.session_id,
            plan.runtime_epoch,
            termloop_agents::AgentState::AwaitingInput,
        );
        assert!(
            runtime
                .obsolete_playbook_evaluator_sessions()
                .unwrap()
                .is_empty()
        );
        assert!(runtime.store.playbook_step_progress().is_empty());
        assert!(
            runtime
                .playbook_evaluation
                .evaluations
                .contains_key(&check_id)
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unattended_evaluator_that_read_its_step_has_started() {
        let (mut runtime, root, project) = pull_request_runtime();
        let now = termloop_platform::current_epoch_ms();
        let claim = claim_at(&mut runtime, &project, now - START_BOUND_MS);
        let (plan, check_id, _) = fresh_plan(&mut runtime, &claim);
        insert_evaluator_session(&mut runtime, &plan);
        // A provider without turn observations still proves work through
        // its MCP read of the step.
        runtime
            .playbook_evaluation
            .evaluations
            .get_mut(&check_id)
            .unwrap()
            .read = true;
        assert!(
            runtime
                .obsolete_playbook_evaluator_sessions()
                .unwrap()
                .is_empty()
        );
        assert!(runtime.store.playbook_step_progress().is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_interactive_unattended_evaluator_that_never_starts_names_folder_trust() {
        let (mut runtime, root, project) = pull_request_runtime();
        let now = termloop_platform::current_epoch_ms();
        let claim = claim_at(&mut runtime, &project, now - START_BOUND_MS);
        let (plan, check_id, _) = fresh_plan(&mut runtime, &claim);
        insert_evaluator_session(&mut runtime, &plan);
        // A wider evaluator permission runs in the terminal interface.
        runtime
            .playbook_evaluation
            .evaluations
            .get_mut(&check_id)
            .unwrap()
            .headless = false;
        runtime.obsolete_playbook_evaluator_sessions().unwrap();
        let answer = step_answer(&runtime);
        assert!(
            answer
                .evidence
                .contains("folder trust, sign-in, subscription, or approval")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_headless_evaluator_that_fails_tells_the_admin_to_check_its_account() {
        let (mut runtime, root, project) = pull_request_runtime();
        let claim = claim_at(
            &mut runtime,
            &project,
            termloop_platform::current_epoch_ms(),
        );
        let (plan, ..) = fresh_plan(&mut runtime, &claim);
        insert_evaluator_session(&mut runtime, &plan);
        // An exit of another runtime epoch is not this evaluator's.
        runtime.note_playbook_evaluator_exit(&plan.session_id, plan.runtime_epoch + 1, 0);
        runtime.note_playbook_evaluator_exit(&plan.session_id, plan.runtime_epoch, 1);
        runtime
            .store
            .mark_session_exited(&runtime.write_authority, &plan.session_id)
            .unwrap();
        assert_eq!(
            runtime.obsolete_playbook_evaluator_sessions().unwrap(),
            vec![plan.session_id.clone()]
        );
        let answer = step_answer(&runtime);
        assert_eq!(answer.verdict, PlaybookStepVerdict::Blocked);
        assert!(answer.evidence.contains("stopped with an error"));
        assert!(answer.evidence.contains("sign-in or subscription"));
        assert!(answer.evidence.contains("termloopctl agent status"));
        assert!(
            !answer
                .evidence
                .contains(&root.to_string_lossy().into_owned())
        );
        assert_eq!(runtime.take_unattended_evaluation_verdicts().len(), 1);
        runtime
            .retire_playbook_evaluator_descriptor(&plan.session_id)
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_headless_evaluator_that_exits_cleanly_without_a_verdict_says_so() {
        let (mut runtime, root, project) = pull_request_runtime();
        let claim = claim_at(
            &mut runtime,
            &project,
            termloop_platform::current_epoch_ms(),
        );
        let (plan, ..) = fresh_plan(&mut runtime, &claim);
        insert_evaluator_session(&mut runtime, &plan);
        runtime.note_playbook_evaluator_exit(&plan.session_id, plan.runtime_epoch, 0);
        runtime
            .store
            .mark_session_exited(&runtime.write_authority, &plan.session_id)
            .unwrap();
        runtime.obsolete_playbook_evaluator_sessions().unwrap();
        let answer = step_answer(&runtime);
        assert_eq!(answer.verdict, PlaybookStepVerdict::Blocked);
        assert!(
            answer
                .evidence
                .contains("exited without reporting a verdict")
        );
        runtime
            .retire_playbook_evaluator_descriptor(&plan.session_id)
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Resolves the evaluator launch from `plan` the way the daemon does:
    /// prepared runtime, Core's own conversation (for Claude, the Session id
    /// Core assigned), the plan's account, and the plan's worktree.
    fn daemon_evaluator_launch(
        plan: &mut AgentLaunchPlan,
        prepare: bool,
    ) -> Result<termloop_invocation::LaunchPayload, termloop_invocation::InvocationError> {
        if prepare {
            plan.prepare_runtime();
        }
        let plan = &*plan;
        let (observation, mcp) = super::super::preview_transport_bindings(plan);
        let conversation = super::super::launch_conversation(
            plan.fork_source_ref.as_ref(),
            plan.history_source_ref.as_ref(),
            plan.resume_ref.as_ref(),
        );
        super::super::playbook_evaluation::playbook_evaluator_launch(
            plan,
            conversation,
            observation,
            mcp.unwrap(),
            plan.has_observed_managed_worktree(),
        )
    }

    #[test]
    fn the_daemon_launch_of_an_unattended_evaluator_resolves_headless_for_both_providers() {
        for agent_id in ["claude", "codex"] {
            let (mut runtime, root, project) = pull_request_runtime();
            let revision = runtime.state_revision();
            runtime
                .store
                .set_project_task_automation_configuration(
                    &runtime.write_authority,
                    termloop_domain::ProjectTaskAutomationConfiguration {
                        project_id: project.clone(),
                        create_worktree: true,
                        worktree_prefix: "termloop".into(),
                        base_ref: Some("refs/remotes/origin/development".into()),
                        agent_id: Some(agent_id.into()),
                        workflow_id: None,
                        model: Some(
                            if agent_id == "claude" {
                                "sonnet"
                            } else {
                                "default"
                            }
                            .into(),
                        ),
                        permission: Some("plan".into()),
                        reasoning: Some("default".into()),
                        kickoff_message: None,
                    },
                    revision,
                )
                .unwrap();
            let claim = claim_at(
                &mut runtime,
                &project,
                termloop_platform::current_epoch_ms(),
            );
            let (mut plan, ..) = fresh_plan(&mut runtime, &claim);
            assert_eq!(plan.agent_id, agent_id);
            assert!(plan.runs_headless_playbook_evaluator());
            if agent_id == "claude" {
                // Core assigns a fresh Claude conversation its Session id.
                assert!(plan.resume_ref.is_some());
            }
            let launch = daemon_evaluator_launch(&mut plan, true)
                .unwrap_or_else(|error| panic!("{agent_id}: {error:?}"));
            let args = launch.args();
            if agent_id == "claude" {
                assert!(args.iter().any(|arg| arg == "-p"));
                let id = &plan.resume_ref.as_ref().unwrap().native_session_id;
                assert!(
                    args.windows(2)
                        .any(|pair| pair[0] == "--session-id" && pair[1] == *id)
                );
            } else {
                assert_eq!(args[0], "exec");
                // `codex exec` never gets an App Server bridge.
                assert!(plan.provider_runtime.codex().is_none());
            }
            // The same launch in a selected agent account.
            plan.account = Some(termloop_agents::AgentAccountContext {
                agent_id: agent_id.into(),
                account_id: "c3dcf1a0-2548-420c-b662-2a2143a567da".into(),
                name: "Work".into(),
                config_directory: Some(root.join("account")),
            });
            let launch = daemon_evaluator_launch(&mut plan, false)
                .unwrap_or_else(|error| panic!("{agent_id} in an account: {error:?}"));
            assert!(
                launch.args().iter().any(|arg| arg == "-p" || arg == "exec"),
                "{agent_id}"
            );
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    /// One unattended run that reads its step and reports it blocked on
    /// GitHub, as the pilot's evaluator did. Returns its Session and result.
    fn blocked_run(
        runtime: &mut CoreRuntime,
        project: &str,
        claimed_at: u64,
        token: &str,
        evidence: &str,
    ) -> (String, Result<Value, crate::CoreError>) {
        let report = (
            PlaybookStepVerdict::Blocked,
            evidence,
            json!({"kind": "connector", "reference": "github"}),
        );
        reported_run(runtime, project, claimed_at, token, report)
    }

    fn reported_run(
        runtime: &mut CoreRuntime,
        project: &str,
        claimed_at: u64,
        token: &str,
        (verdict, evidence, waiting_on): (PlaybookStepVerdict, &str, Value),
    ) -> (String, Result<Value, crate::CoreError>) {
        let claim = runtime
            .claim_next_playbook_step_or_idle(project, format!("check-{token}"), claimed_at)
            .unwrap();
        let (plan, check_id, _) = fresh_plan(runtime, &claim);
        insert_evaluator_session(runtime, &plan);
        runtime.mcp_authorizer.register(
            plan.session_id.clone(),
            plan.runtime_epoch,
            AgentMcpRole::PlaybookEvaluator {
                check_id: check_id.clone(),
            },
            token.into(),
        );
        runtime.read_playbook_evaluation(token).unwrap();
        let result = runtime.complete_playbook_evaluation(
            token,
            &check_id,
            verdict,
            evidence.into(),
            vec![],
            None,
            Some(waiting_on),
            None,
            None,
        );
        (plan.session_id.clone(), result)
    }

    /// Brings the Task's step forward, as a pull-request observation does.
    fn nudge_now(runtime: &mut CoreRuntime) {
        let now = termloop_platform::current_epoch_ms();
        assert!(runtime.nudge_playbook_steps_after(&["pr-task".into()], now - 1_000, 0));
    }

    #[test]
    fn a_run_is_given_the_pull_request_and_gh_only_with_the_servers_own_login() {
        for own_login in [true, false] {
            let (mut runtime, root, project) = pull_request_runtime();
            let source = install_facts(&mut runtime, own_login);
            let now = termloop_platform::current_epoch_ms();
            let claim = claim_at(&mut runtime, &project, now);
            let (plan, ..) = fresh_plan(&mut runtime, &claim);
            let context = plan.playbook_evaluator_context.unwrap();
            assert_eq!(context.github_cli, own_login);
            assert!(matches!(
                context.pull_request,
                termloop_invocation::PlaybookPullRequest::Read { ref description, .. }
                    if description == "Why and how"
            ));
            assert_eq!(*source.asked.lock().unwrap(), [7]);
            // It is given to the run and kept nowhere.
            let stored = format!("{:?}", runtime.store.tasks())
                + &format!("{:?}", runtime.store.playbook_evaluations());
            assert!(!stored.contains("Why and how"));
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    /// Whether asking the step again now starts an agent.
    fn asks_an_agent_again(runtime: &mut CoreRuntime, project: &str, check: &str) -> bool {
        use crate::runtime::playbook_evaluation::workspace::tests::lease_for_test;
        runtime.release_ended_evaluation_workspaces();
        let now = termloop_platform::current_epoch_ms();
        runtime.nudge_playbook_steps_after(&["pr-task".into()], now - 1_000, 0);
        let claim = runtime
            .claim_next_playbook_step_or_idle(project, check.into(), now)
            .unwrap();
        lease_for_test(runtime, &claim);
        match runtime.plan_playbook_evaluation(&claim).unwrap() {
            PlaybookEvaluationLaunch::Fresh { .. } => true,
            PlaybookEvaluationLaunch::Skipped(result) => {
                assert_eq!(result["status"], "idle");
                false
            }
            _ => panic!("an unattended evaluator, or none"),
        }
    }

    /// A step whose agent just answered no, and what its runs are given.
    struct Answered {
        runtime: CoreRuntime,
        root: std::path::PathBuf,
        project: String,
        facts: std::sync::Arc<
            crate::runtime::playbook_evaluation::pull_request_facts::tests::FakeFacts,
        >,
    }

    impl Answered {
        fn no() -> Self {
            use crate::runtime::playbook_evaluation::commit_ci::tests::{FakeCi, install_ci};
            let (mut runtime, root, project) = pull_request_runtime();
            let facts = install_facts(&mut runtime, true);
            install_ci(&mut runtime, FakeCi::reporting(vec![ci("unit", false)]));
            let now = termloop_platform::current_epoch_ms();
            let (session, first) = blocked_run(&mut runtime, &project, now, "first", "A bug.");
            first.unwrap();
            runtime
                .store
                .mark_session_exited(&runtime.write_authority, &session)
                .unwrap();
            Self {
                runtime,
                root,
                project,
                facts,
            }
        }

        fn asks_again(&mut self, check: &str) -> bool {
            asks_an_agent_again(&mut self.runtime, &self.project, check)
        }
    }

    impl Drop for Answered {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.root).ok();
        }
    }

    fn ci(name: &str, passed: bool) -> termloop_providers::CommitCheck {
        use termloop_providers::CommitCheckState as State;
        termloop_providers::CommitCheck {
            name: name.into(),
            state: if passed { State::Passed } else { State::Failed },
            details_url: None,
            actions_job_id: None,
        }
    }

    #[test]
    fn many_refreshes_without_news_cost_no_second_agent_run() {
        use crate::runtime::playbook_evaluation::commit_ci::tests::{FakeCi, install_ci};
        use termloop_providers::ProviderFailure;
        let mut answered = Answered::no();
        let first = step_answer(&answered.runtime);
        for refresh in 0..20 {
            // Reads fail now and then, which is no news.
            *answered.facts.facts.lock().unwrap() = if refresh % 3 == 1 {
                Err(ProviderFailure::ProviderFailure)
            } else {
                Ok(facts("Why and how"))
            };
            assert!(!answered.asks_again(&format!("refresh-{refresh}")));
        }
        assert!(answered.runtime.playbook_evaluation.evaluations.is_empty());
        // The answer stands as it is and is looked at later and later.
        let kept = step_answer(&answered.runtime);
        assert_eq!(
            (&kept.evidence, kept.decided_at_epoch_ms, kept.verdict),
            (&first.evidence, first.decided_at_epoch_ms, first.verdict)
        );
        assert!(kept.backoff_delay_ms > first.backoff_delay_ms);
        // The same results in another order are the same results.
        install_ci(
            &mut answered.runtime,
            FakeCi::reporting(vec![ci("unit", false)]),
        );
        assert!(!answered.asks_again("again"));
    }

    #[test]
    fn each_change_an_answer_depends_on_costs_exactly_one_more_run() {
        use crate::runtime::playbook_evaluation::commit_ci::tests::{FakeCi, install_ci};
        type Change = fn(&mut Answered);
        let changes: [(&str, Change); 5] = [
            ("description", |answered| {
                *answered.facts.facts.lock().unwrap() = Ok(facts("Something else"));
            }),
            ("title", |answered| {
                let mut read = facts("Why and how");
                read.title = "Fix logout".into();
                *answered.facts.facts.lock().unwrap() = Ok(read);
            }),
            ("ci", |answered| {
                install_ci(
                    &mut answered.runtime,
                    FakeCi::reporting(vec![ci("unit", true)]),
                );
            }),
            ("run now", |answered| {
                let routine = step_answer(&answered.runtime).routine_id;
                let now = termloop_platform::current_epoch_ms();
                answered
                    .runtime
                    .run_task_routine_now(&routine, "pr-task", now)
                    .unwrap();
            }),
            ("watched thing", |answered| {
                answered.runtime.forget_answered_steps(&["pr-task".into()]);
            }),
        ];
        for (name, change) in changes {
            let mut answered = Answered::no();
            assert!(!answered.asks_again("before"), "{name}");
            answered.runtime.release_ended_evaluation_workspaces();
            change(&mut answered);
            nudge_now(&mut answered.runtime);
            let now = termloop_platform::current_epoch_ms();
            let project = answered.project.clone();
            // Panics unless an agent starts.
            let (session, second) =
                blocked_run(&mut answered.runtime, &project, now, "second", "Still.");
            second.unwrap();
            let runtime = &mut answered.runtime;
            runtime
                .store
                .mark_session_exited(&runtime.write_authority, &session)
                .unwrap();
            assert!(!answered.asks_again("after"), "{name}");
        }
    }

    #[test]
    fn an_answer_stands_across_restarts_until_something_changes() {
        let mut answered = Answered::no();
        for restart in ["first", "second"] {
            answered.runtime.playbook_evaluation = Default::default();
            install_facts(&mut answered.runtime, true);
            assert!(!answered.asks_again(restart), "{restart}");
        }
        answered.runtime.playbook_evaluation = Default::default();
        let changed = install_facts(&mut answered.runtime, true);
        *changed.facts.lock().unwrap() = Ok(facts("Something else"));
        assert!(answered.asks_again("changed meanwhile"));
    }

    #[test]
    fn an_agent_with_outside_tools_looks_again_after_the_steps_delay_and_not_before() {
        use crate::runtime::playbook_evaluation::unchanged::tests::backdate_answers;
        const QUERY: &str = "mcp__claude_ai_Logs__query";
        let answers = [
            // TermLoop watches a pull request itself, but not what is outside.
            (PlaybookStepVerdict::Waiting, "pullRequest", "7"),
            (PlaybookStepVerdict::Blocked, "connector", "logs"),
        ];
        for (verdict, kind, reference) in answers {
            let (mut runtime, root, project) = pull_request_runtime();
            install_facts(&mut runtime, true);
            runtime
                .handle(
                    "outsideTool.update",
                    json!({"allowed": [QUERY], "expectedRevision": 0}),
                )
                .unwrap();
            runtime
                .handle(
                    "teamAgent.update",
                    json!({
                        "id": "pr-reviewer", "name": "Usage Checker",
                        "description": "Looks at logs", "instructions": "Look for calls.",
                        "provider": "claude", "model": null, "reasoning": null,
                        "outsideTools": [QUERY], "expectedRevision": 0,
                    }),
                )
                .unwrap();
            let mut playbook = runtime
                .store
                .playbook_for_project(&project)
                .unwrap()
                .clone();
            playbook.revision += 1;
            playbook.milestones[0].team_agent_id = Some("pr-reviewer".into());
            let revision = runtime.store.revision();
            runtime
                .store
                .set_playbook_configuration(&runtime.write_authority, playbook, revision)
                .unwrap();
            let now = termloop_platform::current_epoch_ms();
            let (session, first) = reported_run(
                &mut runtime,
                &project,
                now,
                "first",
                (
                    verdict,
                    "No calls yet.",
                    json!({"kind": kind, "reference": reference}),
                ),
            );
            first.unwrap();
            runtime
                .store
                .mark_session_exited(&runtime.write_authority, &session)
                .unwrap();
            let next = |runtime: &CoreRuntime| {
                let answer = step_answer(runtime);
                answer.next_attempt_at_epoch_ms.unwrap() - answer.decided_at_epoch_ms
            };
            assert_eq!(next(&runtime), TEN_MINUTES_MS, "{kind}");
            // Whatever GitHub reports meanwhile neither asks it nor makes the
            // wait longer.
            for refresh in 0..5 {
                assert!(!asks_an_agent_again(
                    &mut runtime,
                    &project,
                    &format!("refresh-{refresh}")
                ));
                assert_eq!(next(&runtime), TEN_MINUTES_MS, "{kind}");
            }
            backdate_answers(&mut runtime, &project, TEN_MINUTES_MS);
            assert!(
                asks_an_agent_again(&mut runtime, &project, "later"),
                "{kind}"
            );
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn the_first_look_at_the_tasks_own_pull_request_costs_no_second_run() {
        let (mut runtime, root, project) = pull_request_runtime();
        install_facts(&mut runtime, true);
        let now = termloop_platform::current_epoch_ms();
        let (session, first) = reported_run(
            &mut runtime,
            &project,
            now,
            "first",
            (
                PlaybookStepVerdict::Waiting,
                "Tests are missing.",
                json!({"kind": "pullRequest", "reference": "7"}),
            ),
        );
        first.unwrap();
        runtime
            .store
            .mark_session_exited(&runtime.write_authority, &session)
            .unwrap();
        for (check, fingerprint, asks) in [("first", "a", false), ("moved", "b", true)] {
            runtime.observe_own_pull_request_for_test("pr-task", fingerprint, now + 1_000);
            assert_eq!(
                asks_an_agent_again(&mut runtime, &project, check),
                asks,
                "{check}"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_run_that_ends_without_an_answer_is_tried_again() {
        let mut answered = Answered::no();
        *answered.facts.facts.lock().unwrap() = Ok(facts("Something else"));
        assert!(answered.asks_again("crashes"));
        answered.runtime.playbook_evaluation.evaluations.clear();
        *answered.facts.facts.lock().unwrap() = Ok(facts("Why and how"));
        answered.runtime.tracker_runtime = Default::default();
        assert!(answered.asks_again("retry"));
    }

    #[test]
    fn a_second_run_records_evidence_with_tabs_and_carriage_returns() {
        let (mut runtime, root, project) = pull_request_runtime();
        let now = termloop_platform::current_epoch_ms();
        let (_, first) = blocked_run(&mut runtime, &project, now, "first", "gh refused the URL.");
        first.unwrap();
        // The next run is given something new, or none would start.
        install_facts(&mut runtime, false);
        nudge_now(&mut runtime);
        let (_, second) = blocked_run(
            &mut runtime,
            &project,
            termloop_platform::current_epoch_ms(),
            "second",
            "Checks:\tfailing\r\nDiff:\tunreadable\r",
        );
        // The store refuses control characters other than a line break; the
        // verdict is kept with them made plain instead of being refused.
        second.unwrap();
        let answer = step_answer(&runtime);
        assert_eq!(answer.evidence, "Checks: failing\nDiff: unreadable");
        assert_eq!(answer.verdict, PlaybookStepVerdict::Blocked);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_refused_verdict_says_why_and_leaves_the_recorded_answer_standing() {
        let (mut runtime, root, project) = pull_request_runtime();
        let now = termloop_platform::current_epoch_ms();
        let (_, first) = blocked_run(&mut runtime, &project, now, "first", "gh refused the URL.");
        first.unwrap();
        let recorded = step_answer(&runtime);
        // The next run is given something new, or none would start.
        install_facts(&mut runtime, false);
        nudge_now(&mut runtime);
        // Claimed a minute ahead of the clock, so the finished record would
        // end before it started and the store refuses the write.
        let (session, second) = blocked_run(
            &mut runtime,
            &project,
            termloop_platform::current_epoch_ms() + 60_000,
            "second",
            "Still unreadable.",
        );
        let Err(crate::CoreError::PlaybookVerdictNotRecorded { refused_by }) = second else {
            panic!("expected a named refusal, got {second:?}");
        };
        assert_eq!(refused_by, "the answer or its evaluation record");
        assert_eq!(step_answer(&runtime), recorded);
        // The evaluator ends; the sweep cannot block the step either.
        runtime
            .store
            .mark_session_exited(&runtime.write_authority, &session)
            .unwrap();
        runtime.obsolete_playbook_evaluator_sessions().unwrap();
        // The first run's answer still stands, and nothing claims the
        // evaluator could not start: it started and read its step.
        assert_eq!(step_answer(&runtime), recorded);
        assert!(runtime.playbook_evaluation.evaluations.is_empty());
        assert!(runtime.playbook_evaluation.waiting.is_empty());
        let record = runtime
            .store
            .playbook_evaluations()
            .iter()
            .find(|record| record.id == "check-second")
            .unwrap();
        assert_eq!(record.outcome, PlaybookEvaluationOutcome::Interrupted);
        assert_eq!(
            record.evidence,
            "The evaluator exited before recording a result."
        );
        // It waits the step's retry delay rather than starting again now.
        assert!(
            runtime
                .claim_next_playbook_step_or_idle(
                    &project,
                    "third".into(),
                    termloop_platform::current_epoch_ms() + 60_000
                )
                .unwrap()
                .capability
                .is_none()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn both_agents_are_given_the_same_ci_results_for_the_leased_commit() {
        use crate::companion_integrations::playbook_runtime::tests::{
            HEAD_A, import_pull_request_task, pipeline_runtime_with_steward,
        };
        use crate::runtime::playbook_evaluation::commit_ci::tests::{FakeCi, install_ci};
        use crate::runtime::playbook_evaluation::workspace::tests::name_evaluator_agent;
        let ci_section = |agent_id: &str| {
            let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
            runtime.configure_agent_observations(crate::test_agent_observation_transport(
                root.clone(),
            ));
            import_pull_request_task(&mut runtime, &root, &project, Some(HEAD_A));
            name_evaluator_agent(&mut runtime, &project, agent_id);
            let ci = install_ci(&mut runtime, FakeCi::failing_build());
            let claim = claim_at(
                &mut runtime,
                &project,
                termloop_platform::current_epoch_ms(),
            );
            let (mut plan, ..) = fresh_plan(&mut runtime, &claim);
            plan.interactive_options.as_mut().unwrap().model = "default".into();
            assert_eq!(plan.agent_id, agent_id);
            assert!(plan.runs_headless_playbook_evaluator());
            assert_eq!(
                ci.asked.lock().unwrap()[0],
                format!("checks acme/widgets {HEAD_A}")
            );
            let (observation, mcp) = super::super::preview_transport_bindings(&plan);
            let launch = super::super::playbook_evaluation::playbook_evaluator_launch(
                &plan,
                termloop_invocation::AgentConversationLaunch::Fresh { resume_ref: None },
                observation,
                mcp.unwrap(),
                false,
            )
            .unwrap();
            let prompt = launch.delivered_prompt().unwrap();
            std::fs::remove_dir_all(root).unwrap();
            let start = prompt.find("TermLoop read what CI reported").unwrap();
            let end = prompt
                .find("When the completion rule depends on CI")
                .unwrap();
            prompt[start..end].to_owned()
        };
        let claude = ci_section("claude");
        assert!(claude.contains("- CI results: `reported`"));
        assert!(claude.contains("- Checks by state: failed 1, passed 1"));
        assert!(claude.contains(r#""logEnd":"3 tests failed""#));
        assert_eq!(claude, ci_section("codex"));
    }

    #[test]
    fn only_a_watched_step_is_given_review_feedback_and_its_yes_covers_a_conflict() {
        use crate::companion_integrations::playbook_runtime::tests::{
            HEAD_A, import_pull_request_task, pipeline_runtime_with_steward,
        };
        use crate::runtime::playbook_evaluation::review_feedback::tests::{
            feedback, healthy, install_watch,
        };
        use crate::runtime::playbook_evaluation::workspace::tests::name_evaluator_agent;
        use termloop_domain::PlaybookWatchedConflict;
        for watched in [false, true] {
            let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
            runtime.configure_agent_observations(crate::test_agent_observation_transport(
                root.clone(),
            ));
            import_pull_request_task(&mut runtime, &root, &project, Some(HEAD_A));
            name_evaluator_agent(&mut runtime, &project, "claude");
            let mut playbook = runtime
                .store
                .playbook_for_project(&project)
                .unwrap()
                .clone();
            playbook.revision += 1;
            playbook.milestones[0].keep_watching = watched;
            let revision = runtime.store.revision();
            runtime
                .store
                .set_playbook_configuration(&runtime.write_authority, playbook, revision)
                .unwrap();
            let mut read = healthy(HEAD_A);
            read.conflicting = Some(true);
            read.feedback = vec![feedback(
                "c1",
                termloop_providers::ReviewFeedbackKind::Comment,
                5,
            )];
            let source = install_watch(&mut runtime, read);
            let claim = claim_at(
                &mut runtime,
                &project,
                termloop_platform::current_epoch_ms(),
            );
            let (plan, ..) = fresh_plan(&mut runtime, &claim);
            let given = plan.playbook_evaluator_context.unwrap().review_feedback;
            let watch = runtime.store.playbook_pull_request_watch("pr-task");
            let conflict = watch.map(|watch| watch.conflict);
            if let Some(watch) = watch {
                let run = &claim.capability.as_ref().unwrap().check_id;
                assert_eq!(watch.reads.len(), 1);
                assert_eq!(&watch.reads[0].run_id, run);
                assert!(watch.reads[0].seen.is_some());
                assert_eq!(watch.reads[0].yes_at_epoch_ms, None);
            }
            if watched {
                let Some(termloop_invocation::PlaybookReviewFeedback::Read {
                    conflicting: Some(true),
                    items,
                    complete: true,
                }) = given
                else {
                    panic!("the feedback was read");
                };
                assert_eq!(items[0].text.as_deref(), Some("text of c1"));
                assert_eq!(
                    conflict,
                    Some(PlaybookWatchedConflict::Conflicting {
                        since_epoch_ms: None
                    })
                );
            } else {
                assert_eq!((given, conflict), (None, None));
                assert!(source.asked.lock().unwrap().is_empty());
            }
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn both_agents_launch_in_the_leased_worktree_and_are_told_its_commit() {
        use crate::companion_integrations::playbook_runtime::tests::{
            import_pull_request_task, pipeline_runtime_with_steward,
        };
        use crate::runtime::playbook_evaluation::workspace::{EvaluationWorkspaceStep, tests};
        use crate::runtime::playbook_evaluation::workspace_worktree::EVALUATION_WORKTREES_DIRECTORY;
        use std::path::PathBuf;
        use termloop_gitio::test_support;
        for agent_id in ["claude", "codex"] {
            let fixture =
                crate::runtime::playbook_evaluation::workspace_worktree::tests::Fixture::new();
            fixture.commit("app.txt", "one\n");
            let head = fixture.pull_request("feature", "change\n");
            let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
            let folder = PathBuf::from(
                &runtime
                    .store
                    .projects()
                    .iter()
                    .find(|candidate| candidate.id == project)
                    .unwrap()
                    .folder_path,
            );
            test_support::initialize_repository(&fixture.runner, &folder).unwrap();
            test_support::set_remote_url(&fixture.runner, &folder, "origin", &fixture.upstream)
                .unwrap();
            runtime.configure_agent_observations(crate::test_agent_observation_transport(
                root.clone(),
            ));
            import_pull_request_task(&mut runtime, &root, &project, Some(&head));
            tests::name_evaluator_agent(&mut runtime, &project, agent_id);
            runtime.configure_evaluation_workspaces(std::sync::Arc::new(fixture.pool()));
            let claim = runtime
                .claim_next_playbook_step_or_idle(
                    &project,
                    "evaluation-check".into(),
                    termloop_platform::current_epoch_ms(),
                )
                .unwrap();
            let EvaluationWorkspaceStep::Prepare(plan) =
                runtime.lease_evaluation_workspace(&claim).unwrap()
            else {
                panic!("the evaluator needs a workspace");
            };
            let prepared = plan.prepare();
            assert!(
                runtime
                    .settle_evaluation_workspace(&claim, prepared)
                    .unwrap()
                    .is_none()
            );
            let PlaybookEvaluationLaunch::Fresh { plan, .. } =
                runtime.plan_playbook_evaluation(&claim).unwrap()
            else {
                panic!("a fresh evaluator starts");
            };
            assert_eq!(plan.agent_id, agent_id);
            let cwd = fixture
                .root
                .join("state")
                .join(EVALUATION_WORKTREES_DIRECTORY)
                .join(&project)
                .join("termloop-evaluation-1");
            assert_eq!(plan.cwd, cwd.to_str().unwrap());
            assert_eq!(
                std::fs::read_to_string(cwd.join("change.txt")).unwrap(),
                "change\n"
            );
            assert!(plan.runs_headless_playbook_evaluator());
            let checkout = &plan.playbook_evaluator_context.as_ref().unwrap().checkout;
            assert_eq!(checkout.commit, head);
            assert_eq!(
                checkout.reason,
                termloop_invocation::PlaybookEvaluatorCheckoutReason::PullRequestHead
            );
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}
