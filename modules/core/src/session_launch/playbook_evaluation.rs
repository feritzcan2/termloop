use serde_json::{Value, json};

use super::{AgentLaunchPlan, AgentMcpRole, TaskLaunchGuard};
use crate::companion_integrations::tracker_runtime::StewardRoutineClaim;
use crate::runtime::playbook_evaluation::change_comparison;
use crate::runtime::playbook_evaluation::unchanged::AnswerFacts;
use crate::{CoreError, CoreRuntime, required_string, store_error};
use termloop_domain::{
    AgentRunNote, PlaybookEvaluationOutcome as Outcome, PlaybookEvaluationRecord,
};

pub enum PlaybookEvaluationLaunch {
    Fork {
        plan: Box<AgentLaunchPlan>,
        check_id: String,
        result: Value,
    },
    /// A fresh evaluator in the Task's checkout, for a Task without an Agent
    /// that can be forked.
    Fresh {
        plan: Box<AgentLaunchPlan>,
        check_id: String,
        result: Value,
    },
    Delegated(Value),
    Skipped(Value),
    Steward(Value),
}

impl CoreRuntime {
    pub fn plan_playbook_evaluation(
        &mut self,
        claim: &StewardRoutineClaim,
    ) -> Result<PlaybookEvaluationLaunch, CoreError> {
        let Some(capability) = claim.capability.as_ref() else {
            return Ok(PlaybookEvaluationLaunch::Steward(claim.result.clone()));
        };
        let Some(task_id) = self.tracker_check_task_id(capability)? else {
            return Ok(PlaybookEvaluationLaunch::Steward(claim.result.clone()));
        };
        let now = termloop_platform::current_epoch_ms();
        self.validate_current_check(capability, now)?;
        if let Some(evaluation) = self
            .playbook_evaluation
            .evaluations
            .get(&capability.check_id)
        {
            self.validate_playbook_evaluation(evaluation, now)?;
            return Ok(PlaybookEvaluationLaunch::Delegated(delegated_result(
                &capability.check_id,
                evaluation.source_session_id.as_deref(),
                &evaluation.session_id,
            )));
        }
        if self.hand_back_off_change(capability) {
            return Ok(PlaybookEvaluationLaunch::Skipped(
                serde_json::json!({"status": "idle"}),
            ));
        }
        let trial = self.is_step_trial(&capability.check_id);
        if !trial {
            self.playbook_evaluation
                .waiting
                .remove(&(capability.tracker_id.clone(), task_id.clone()));
        }
        let comparing = change_comparison::pair_of(&claim.result).is_some();
        let claim = &self.with_compared_bases(claim)?;
        // Evaluate through a fork of the Agent that did the work: it knows
        // where the evidence is. A Task with no such Agent waits for one
        // rather than getting an evaluator that never saw the work. A fresh
        // evaluator only stands in when that Agent exists but cannot fork,
        // or for a Task imported from a pull request, which never gets an
        // Agent of its own. Two pull requests are never compared by an agent
        // that worked on them.
        let source = if comparing {
            None
        } else {
            self.select_playbook_source(&capability.project_id, &task_id, now)?
        };
        let (mut plan, source) = match source {
            Some(source) => match self.plan_evaluation_fork(&source) {
                Ok(plan) => (plan, Some(source)),
                Err(reason) => {
                    match self.plan_fresh_playbook_evaluator(&capability.project_id, &task_id)? {
                        Some(plan) => (plan, None),
                        None => {
                            return Ok(PlaybookEvaluationLaunch::Skipped(
                                self.defer_playbook_evaluation(claim, reason)?,
                            ));
                        }
                    }
                }
            },
            None if self.task_is_pull_request_import(&task_id) => {
                match self.plan_unattended_playbook_evaluator(
                    capability,
                    &task_id,
                    &claim.result,
                )? {
                    Ok(plan) => (plan, None),
                    Err(reason) => {
                        return Ok(PlaybookEvaluationLaunch::Skipped(
                            self.defer_playbook_evaluation(claim, reason)?,
                        ));
                    }
                }
            }
            None => {
                return Ok(PlaybookEvaluationLaunch::Skipped(
                    self.defer_playbook_evaluation(claim, "noUnambiguousTaskAgent")?,
                ));
            }
        };
        let unattended = plan.playbook_evaluator_context.is_some();
        plan.mcp_role = AgentMcpRole::PlaybookEvaluator {
            check_id: capability.check_id.clone(),
        };
        // A Team agent brings its own model and permission.
        let team_agent = plan
            .playbook_evaluator_context
            .as_ref()
            .is_some_and(|context| context.team_agent.is_some());
        let settings = self
            .store
            .steward_configurations()
            .iter()
            .find(|configuration| configuration.project_id == capability.project_id)
            .map(|configuration| configuration.playbook_evaluator.clone())
            .unwrap_or_default();
        // The step being evaluated may choose its own model; a provider it
        // leaves unset follows the Project setting.
        let step_models = if trial {
            self.claimed_step_milestone(capability)
                .and_then(|step| step.evaluator_models.clone())
        } else {
            self.playbook_step_evaluator_models(&task_id, &capability.tracker_id)
        };
        let step_model =
            step_models.and_then(|models| models.model_for(&plan.agent_id).map(str::to_owned));
        let model = step_model.or(match plan.agent_id.as_str() {
            "codex" => settings.codex_model,
            "claude" => settings.claude_model,
            _ => None,
        });
        let selection = plan.interactive_options.get_or_insert_default();
        if !team_agent {
            if let Some(model) = model {
                selection.model = model;
            }
            selection.permission = settings.permission;
        }
        if comparing {
            selection.permission = "plan".into();
        }
        // Every unattended evaluator of a step; a comparison is asked once,
        // and a trial never stands in for a check.
        let facts = plan
            .playbook_evaluator_context
            .as_ref()
            .filter(|_| !comparing && !trial)
            .map(|context| {
                let agent = (&plan.agent_id, &plan.interactive_options);
                let facts = AnswerFacts::of(context, &agent, &claim.result);
                self.complete_answer_facts(facts, claim, &task_id)
            });
        if let Some(facts) = &facts
            && let Some(kept) = self.keep_unchanged_answer(claim, &task_id, facts, now)?
        {
            return Ok(PlaybookEvaluationLaunch::Skipped(kept));
        }
        // The generated Session name; a fresh evaluator is not a fork.
        plan.fork_name = Some("Playbook evaluation".into());
        match self.reserve_playbook_evaluation(
            claim,
            source.clone(),
            plan.session_id.clone(),
            plan.runtime_epoch,
        ) {
            Ok(()) => {}
            Err(CoreError::HelperCapacityExhausted) => {
                return Ok(PlaybookEvaluationLaunch::Skipped(
                    self.defer_playbook_evaluation(claim, "evaluationCapacity")?,
                ));
            }
            Err(error) => return Err(error),
        }
        if unattended {
            self.mark_unattended_playbook_evaluation(
                &capability.check_id,
                &plan.session_id,
                plan.runs_headless_playbook_evaluator(),
                facts,
            );
            // No action goes on from a trial.
            if !trial {
                self.note_step_conversation(&plan, &capability.check_id);
            }
        }
        if let Err(error) = self.record_playbook_evaluation_start(&plan, &capability.check_id) {
            self.playbook_evaluation
                .evaluations
                .remove(&capability.check_id);
            return Err(error);
        }
        let result = delegated_result(&capability.check_id, source.as_deref(), &plan.session_id);
        let check_id = capability.check_id.clone();
        Ok(match source {
            Some(_) => PlaybookEvaluationLaunch::Fork {
                result,
                check_id,
                plan: Box::new(plan),
            },
            None => PlaybookEvaluationLaunch::Fresh {
                result,
                check_id,
                plan: Box::new(plan),
            },
        })
    }

    fn plan_evaluation_fork(&self, source: &str) -> Result<AgentLaunchPlan, &'static str> {
        let provider = self
            .store
            .sessions()
            .iter()
            .find(|s| s.id == source)
            .and_then(|s| s.process.agent_id.as_deref());
        if !provider.is_some_and(|id| {
            self.observation_transport
                .as_ref()
                .is_some_and(|t| t.native_fork_supported(id))
        }) {
            return Err("forkUnsupported");
        }
        match self.plan_agent_fork(json!({"sessionId": source})) {
            Ok(plan) if plan.mcp_token.is_some() => Ok(plan),
            _ => Err("forkUnavailable"),
        }
    }

    /// Plans a fresh evaluator with the last ordinary Agent provider and
    /// launch selection, in the Task's managed worktree or else the Project
    /// checkout. `None` when no provider is known or it cannot carry the
    /// evaluator's MCP tools.
    fn plan_fresh_playbook_evaluator(
        &self,
        project_id: &str,
        task_id: &str,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        let Some(saved) = self.store.last_agent_launch_selection().cloned() else {
            return Ok(None);
        };
        if !self.can_run_playbook_evaluator(&saved.agent_id) {
            return Ok(None);
        }
        self.plan_fresh_evaluator_launch(project_id, task_id, &saved.agent_id, saved.selection)
    }

    /// Whether `agent_id` can run an evaluator: a known executable whose
    /// provider carries the evaluator's MCP tools.
    pub(crate) fn can_run_playbook_evaluator(&self, agent_id: &str) -> bool {
        termloop_agents::executable_for(agent_id).is_some()
            && self
                .observation_transport
                .as_ref()
                .is_some_and(|transport| transport.mcp_http_supported(agent_id))
    }

    /// A fresh, non-forked evaluator launch of `agent_id` with `selection`, in
    /// the Task's managed worktree or else the Project checkout. `None` when
    /// that folder is reserved or the launch cannot carry MCP tools.
    pub(super) fn plan_fresh_evaluator_launch(
        &self,
        project_id: &str,
        task_id: &str,
        agent_id: &str,
        selection: termloop_domain::AgentLaunchSelection,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id && task.project_id == project_id)
            .ok_or(CoreError::NotFound)?;
        let guard = task.worktree.as_ref().and_then(|binding| {
            self.store
                .managed_worktrees()
                .iter()
                .find(|proof| {
                    proof.task_id == task.id
                        && proof.worktree_generation == task.worktree_generation
                })
                .map(|proof| TaskLaunchGuard {
                    task_id: task.id.clone(),
                    managed_worktree_operation_id: proof.operation_id.clone(),
                    worktree_generation: proof.worktree_generation,
                    cwd: binding.path.clone(),
                    repository_common_dir: proof.repository_common_dir.clone(),
                    branch_ref: proof.branch_ref.clone(),
                })
        });
        let cwd = match &guard {
            Some(guard) => guard.cwd.clone(),
            None => self
                .store
                .projects()
                .iter()
                .find(|project| project.id == project_id)
                .ok_or(CoreError::NotFound)?
                .folder_path
                .clone(),
        };
        self.plan_evaluator_launch_in(project_id, cwd, guard, agent_id, selection)
    }

    /// A fresh evaluator launch in exactly `cwd`.
    pub(super) fn plan_evaluator_launch_in(
        &self,
        project_id: &str,
        cwd: String,
        guard: Option<TaskLaunchGuard>,
        agent_id: &str,
        selection: termloop_domain::AgentLaunchSelection,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        if self
            .ensure_launch_not_reserved(std::path::Path::new(&cwd))
            .is_err()
        {
            return Ok(None);
        }
        let mut plan = match self.plan_agent_launch_at(
            project_id.to_owned(),
            cwd,
            agent_id.to_owned(),
            uuid::Uuid::new_v4().to_string(),
            AgentMcpRole::Interactive,
        ) {
            Ok(plan) if plan.mcp_token.is_some() => plan,
            _ => return Ok(None),
        };
        plan.set_account(self.resolve_agent_account(agent_id, selection.account_id.as_deref())?);
        plan.interactive_options = Some(selection);
        plan.task_guard_requires_observation = guard.is_some();
        plan.task_guard = guard;
        Ok(Some(plan))
    }

    fn record_playbook_evaluation_start(
        &mut self,
        plan: &AgentLaunchPlan,
        check_id: &str,
    ) -> Result<(), CoreError> {
        let evaluation = self
            .playbook_evaluation
            .evaluations
            .get(check_id)
            .ok_or(CoreError::TrackerReportStale)?;
        let source = match &evaluation.source_session_id {
            Some(id) => Some(
                self.store
                    .sessions()
                    .iter()
                    .find(|s| &s.id == id)
                    .ok_or(CoreError::NotFound)?,
            ),
            None => None,
        };
        let task = self
            .store
            .tasks()
            .iter()
            .find(|t| t.id == evaluation.task_id)
            .ok_or(CoreError::NotFound)?;
        let selection = plan.interactive_options.clone().unwrap_or_default();
        let step = &evaluation.assignment["step"];
        let record = PlaybookEvaluationRecord {
            id: check_id.to_owned(),
            project_id: evaluation.capability.project_id.clone(),
            task_id: task.id.clone(),
            task_title: task.title.clone(),
            milestone_id: required_string(step, "milestoneId")?,
            milestone_title: required_string(step, "title")?,
            source_session_id: source.map(|source| source.id.clone()),
            source_name: source
                .map(|source| source.name.clone().unwrap_or_else(|| plan.agent_id.clone())),
            session_id: plan.session_id.clone(),
            agent_id: plan.agent_id.clone(),
            model: selection.model,
            permission: selection.permission,
            started_at_epoch_ms: evaluation.capability.claimed_at_epoch_ms,
            finished_at_epoch_ms: None,
            outcome: Outcome::InProgress,
            evidence: String::new(),
            agent_report: recorded_agent_report(&step["tasks"][0]["agentReport"]),
            criteria: vec![],
            pull_request_number: None,
            rewound_to: None,
            steward_wake: None,
            exit_taken: None,
            commands: None,
            trial: self.is_step_trial(check_id),
            reading_only: plan
                .playbook_evaluator_context
                .as_ref()
                .is_some_and(|context| context.reading_only),
            team_agent_id: plan
                .playbook_evaluator_context
                .as_ref()
                .filter(|context| context.team_agent.is_some())
                .and_then(|_| {
                    self.assigned_team_agent_id(
                        &evaluation.capability.project_id,
                        &evaluation.assignment,
                    )
                })
                .map(str::to_owned),
        };
        let note = AgentRunNote {
            asked: step["completeWhen"].as_str().map(str::to_owned),
            commit: self
                .evaluation_workspace(check_id)
                .map(|(prepared, _)| prepared.workspace.commit.clone()),
            ..AgentRunNote::default()
        };
        let agent = self.team_agent(record.team_agent_id.as_deref());
        let (project_id, task_id) = (record.project_id.clone(), record.task_id.clone());
        self.store
            .start_playbook_evaluation(&self.write_authority, record)
            .map_err(store_error)?;
        self.note_agent_run(&project_id, check_id, Some(&task_id), agent.as_ref(), note);
        Ok(())
    }

    pub(super) fn revalidate_playbook_evaluator_launch(
        &self,
        plan: &AgentLaunchPlan,
    ) -> Result<(), CoreError> {
        if let AgentMcpRole::PlaybookEvaluator { check_id } = &plan.mcp_role {
            let evaluation = self
                .playbook_evaluation
                .evaluations
                .get(check_id)
                .filter(|e| {
                    e.session_id == plan.session_id && e.runtime_epoch == plan.runtime_epoch
                })
                .ok_or(CoreError::TrackerReportStale)?;
            self.validate_playbook_evaluation(evaluation, termloop_platform::current_epoch_ms())?;
            // An admin may have taken a tool back since the run was planned.
            let outside_tools = plan
                .playbook_evaluator_context
                .as_ref()
                .and_then(|context| context.team_agent.as_ref())
                .map_or(&[][..], |agent| &agent.outside_tools);
            if !outside_tools.is_empty()
                && !self
                    .assigned_team_agent(&evaluation.capability.project_id, &evaluation.assignment)
                    .is_some_and(|agent| {
                        agent.is_ok_and(|(agent, _)| agent.outside_tools == outside_tools)
                    })
            {
                return Err(CoreError::TrackerReportStale);
            }
        }
        Ok(())
    }
}

impl AgentLaunchPlan {
    /// An unattended evaluator, a fresh one for a Task without its own Agent,
    /// that runs once and non-interactively instead of in the provider's
    /// terminal interface: nobody could answer a prompt there. Only the
    /// read-only `plan` selection runs this way; a Project that set a wider
    /// evaluator permission keeps its interactive launch.
    pub(super) fn runs_headless_playbook_evaluator(&self) -> bool {
        self.playbook_evaluator_context.is_some()
            && self.fork_source_ref.is_none()
            && matches!(self.agent_id.as_str(), "claude" | "codex")
            && self
                .interactive_options
                .as_ref()
                .is_some_and(|selection| selection.permission == "plan")
    }
}

/// The evaluator launch for `plan`. Only a fresh evaluator of a Task without
/// its own Agent carries Task context, and runs headless under the read-only
/// selection; every other evaluator, forks included, gets the evaluator
/// prompt alone in the provider's terminal interface.
pub(super) fn playbook_evaluator_launch(
    plan: &AgentLaunchPlan,
    conversation: termloop_invocation::AgentConversationLaunch<'_>,
    observation: Option<termloop_invocation::AgentObservationLaunch<'_>>,
    mcp: termloop_invocation::AgentMcpLaunch<'_>,
    managed_worktree: bool,
) -> Result<termloop_invocation::LaunchPayload, termloop_invocation::InvocationError> {
    let selection = plan.interactive_options.clone().unwrap_or_default();
    let conversation = conversation.in_account(plan.account.as_ref());
    match plan.playbook_evaluator_context.as_ref() {
        Some(context) if plan.runs_headless_playbook_evaluator() => {
            termloop_invocation::playbook_evaluator_headless(
                &plan.agent_id,
                &plan.cwd,
                &selection,
                conversation,
                // Codex exec reports through neither hooks nor an App Server.
                observation.filter(|_| plan.agent_id == "claude"),
                mcp,
                managed_worktree,
                context,
            )
        }
        Some(context) if plan.fork_source_ref.is_none() => {
            termloop_invocation::playbook_evaluator_with_task_context(
                &plan.agent_id,
                &plan.cwd,
                &selection,
                conversation,
                observation,
                mcp,
                managed_worktree,
                context,
            )
        }
        _ => termloop_invocation::playbook_evaluator_for_conversation(
            &plan.agent_id,
            &plan.cwd,
            &selection,
            conversation,
            observation,
            mcp,
            managed_worktree,
        ),
    }
}

fn delegated_result(check_id: &str, source: Option<&str>, evaluator: &str) -> Value {
    json!({"status": "delegated", "checkId": check_id, "evaluation": {
        "sourceSessionId": source, "sessionId": evaluator,
        "selection": if source.is_some() { "observedTaskWorkOrCanonicalAgent" } else { "freshEvaluator" },
    }})
}

/// The Task Agent's claim as the evaluator received it. A claim that does not
/// fit a receipt is left out rather than truncated into something it never said.
fn recorded_agent_report(report: &Value) -> Option<termloop_domain::PlaybookEvaluationAgentReport> {
    let status = match report["status"].as_str()? {
        "reached" => termloop_domain::PlaybookAgentReportStatus::Reached,
        "blocked" => termloop_domain::PlaybookAgentReportStatus::Blocked,
        _ => return None,
    };
    Some(termloop_domain::PlaybookEvaluationAgentReport {
        status,
        evidence: report["evidence"].as_str()?.to_owned(),
        reported_at_epoch_ms: report["reportedAtEpochMs"].as_u64()?,
    })
    .filter(termloop_domain::PlaybookEvaluationAgentReport::is_valid)
}

#[cfg(test)]
mod desktop_state_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion_integrations::playbook_runtime::tests::pipeline_runtime;
    use crate::runtime::playbook_evaluation::tests::attach_agents;
    #[test]
    fn evaluator_settings_override_only_the_fork_and_defaults_inherit_the_source_model() {
        for model in [None, Some("gpt-6-luna"), Some("default")] {
            for permission in ["plan", "default", "acceptEdits", "bypassPermissions"] {
                let (mut runtime, root, project) = pipeline_runtime();
                attach_agents(&mut runtime, &root, &["source"]);
                let mut configuration = runtime.store.steward_configurations()[0].clone();
                configuration.playbook_evaluator = termloop_domain::PlaybookEvaluatorSettings {
                    codex_model: model.map(str::to_owned),
                    claude_model: Some("haiku".into()),
                    permission: permission.into(),
                };
                runtime
                    .store
                    .set_steward_configuration(
                        &runtime.write_authority,
                        configuration,
                        runtime.state_revision(),
                    )
                    .unwrap();
                let claim = runtime
                    .claim_next_playbook_step_or_idle(
                        &project,
                        "evaluation-check".into(),
                        termloop_platform::current_epoch_ms(),
                    )
                    .unwrap();
                let PlaybookEvaluationLaunch::Fork { mut plan, .. } =
                    runtime.plan_playbook_evaluation(&claim).unwrap()
                else {
                    panic!("expected evaluation fork");
                };
                let selection = plan.interactive_options.as_ref().unwrap();
                assert_eq!(selection.model, model.unwrap_or("gpt-6-astra"));
                assert_eq!(selection.permission, permission);
                assert_eq!(selection.reasoning, "high");
                plan.prepare_codex_fork_launch().unwrap();
                let launch = plan.prepared_launch.as_ref().unwrap();
                assert_eq!(
                    launch.inspectable_manifest().target.model,
                    model.unwrap_or("gpt-6-astra")
                );
                assert_eq!(
                    launch
                        .codex_resume_permissions()
                        .unwrap()
                        .permission()
                        .as_launch_selection(),
                    permission
                );
                let source = runtime
                    .store
                    .sessions()
                    .iter()
                    .find(|s| s.id == "source")
                    .unwrap();
                assert_eq!(source.launch_selection.model, "gpt-6-astra");
                assert_eq!(source.launch_selection.permission, "bypassPermissions");
                std::fs::remove_dir_all(root).unwrap();
            }
        }
    }

    #[test]
    fn a_step_model_overrides_the_project_setting_for_its_provider_only() {
        for (step_codex, expected) in [
            (Some("gpt-6-sol"), "gpt-6-sol"),
            // A step that names only another provider's model follows the
            // Project setting for this one.
            (None, "gpt-6-luna"),
        ] {
            let (mut runtime, root, project) = pipeline_runtime();
            attach_agents(&mut runtime, &root, &["source"]);
            let mut configuration = runtime.store.steward_configurations()[0].clone();
            configuration.playbook_evaluator.codex_model = Some("gpt-6-luna".into());
            runtime
                .store
                .set_steward_configuration(
                    &runtime.write_authority,
                    configuration,
                    runtime.state_revision(),
                )
                .unwrap();
            let mut playbook = runtime
                .store
                .playbook_for_project(&project)
                .unwrap()
                .clone();
            for milestone in &mut playbook.milestones {
                milestone.evaluator_models = Some(termloop_domain::PlaybookStepEvaluatorModels {
                    codex_model: step_codex.map(str::to_owned),
                    claude_model: Some("haiku".into()),
                });
            }
            runtime
                .store
                .set_playbook_configuration(
                    &runtime.write_authority,
                    playbook,
                    runtime.state_revision(),
                )
                .unwrap();
            let claim = runtime
                .claim_next_playbook_step_or_idle(
                    &project,
                    "evaluation-check".into(),
                    termloop_platform::current_epoch_ms(),
                )
                .unwrap();
            let PlaybookEvaluationLaunch::Fork { plan, .. } =
                runtime.plan_playbook_evaluation(&claim).unwrap()
            else {
                panic!("expected evaluation fork");
            };
            assert_eq!(plan.interactive_options.as_ref().unwrap().model, expected);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    fn remember_last_launch(runtime: &mut CoreRuntime) {
        let mut remembered = runtime
            .store
            .sessions()
            .iter()
            .find(|s| s.id == "steward-session")
            .unwrap()
            .clone();
        remembered.id = "remembered".into();
        remembered.process.template_ref = Some("builtin.agent.interactive".into());
        remembered.process.cwd = "/elsewhere".into();
        remembered.launch_selection =
            termloop_domain::AgentLaunchSelection::new("gpt-6-astra", "bypassPermissions", "high");
        runtime
            .store
            .insert_session_and_remember_agent_launch(&runtime.write_authority, remembered)
            .unwrap();
    }

    #[test]
    fn a_task_without_an_agent_waits_instead_of_getting_a_fresh_evaluator() {
        let (mut runtime, root, project) = pipeline_runtime();
        runtime.configure_agent_observations(crate::test_agent_observation_transport(root.clone()));
        remember_last_launch(&mut runtime);
        let claim = runtime
            .claim_next_playbook_step_or_idle(
                &project,
                "evaluation-check".into(),
                termloop_platform::current_epoch_ms(),
            )
            .unwrap();
        let PlaybookEvaluationLaunch::Skipped(result) =
            runtime.plan_playbook_evaluation(&claim).unwrap()
        else {
            panic!("a Task without an Agent must not launch an evaluator");
        };
        assert_eq!(result["evaluation"]["mode"], "waitingForTaskAgent");
        assert_eq!(result["evaluation"]["reason"], "noUnambiguousTaskAgent");
        assert!(runtime.store.playbook_evaluations().is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_task_agent_that_cannot_fork_gets_a_fresh_evaluator_from_the_last_launch_selection() {
        let (mut runtime, root, project) = pipeline_runtime();
        crate::runtime::playbook_evaluation::tests::attach_agents(&mut runtime, &root, &["source"]);
        let mut transport = crate::test_agent_observation_transport(root.clone());
        for capability in transport.agents.values_mut() {
            capability.native_fork_supported = false;
        }
        runtime.configure_agent_observations(transport);
        remember_last_launch(&mut runtime);

        let claim = runtime
            .claim_next_playbook_step_or_idle(
                &project,
                "evaluation-check".into(),
                termloop_platform::current_epoch_ms(),
            )
            .unwrap();
        let PlaybookEvaluationLaunch::Fresh {
            plan,
            check_id,
            result,
        } = runtime.plan_playbook_evaluation(&claim).unwrap()
        else {
            panic!("a Task Agent that cannot fork must still be evaluated");
        };
        assert_eq!(plan.agent_id, "codex");
        assert!(matches!(
            plan.mcp_role,
            AgentMcpRole::PlaybookEvaluator { ref check_id } if check_id == "evaluation-check"
        ));
        assert!(plan.fork_source_ref.is_none());
        let selection = plan.interactive_options.as_ref().unwrap();
        assert_eq!(selection.model, "gpt-6-astra");
        // The evaluator's own permission applies, never the remembered one.
        assert_eq!(selection.permission, "plan");
        assert!(result["evaluation"]["sourceSessionId"].is_null());
        assert_eq!(result["evaluation"]["selection"], "freshEvaluator");
        let record = &runtime.store.playbook_evaluations()[0];
        assert!(record.source_session_id.is_none() && record.source_name.is_none());

        // A fresh evaluator that cannot start leaves the step waiting with its
        // own reason instead of a fork's.
        let deferred = runtime.fail_playbook_evaluation_launch(&check_id).unwrap();
        assert_eq!(deferred["evaluation"]["reason"], "evaluatorUnavailable");
        std::fs::remove_dir_all(root).unwrap();
    }
}
