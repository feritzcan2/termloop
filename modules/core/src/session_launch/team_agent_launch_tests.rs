//! The unattended launch of a Playbook step that names a Team agent.

use super::PlaybookEvaluationLaunch;
use crate::companion_integrations::playbook_runtime::tests::{
    HEAD_A, import_pull_request_task, pipeline_runtime_with_steward,
};
use crate::{CoreRuntime, team_agents};
use serde_json::{Value, json};
use termloop_invocation::LaunchPayload;

/// A Teams Project whose imported pull request stands at a step naming
/// `agent_id`. Its Task automation agent and the step's own model both name
/// something else, so a launch that follows either shows.
fn runtime_with_step_agent(agent_id: Option<&str>) -> (CoreRuntime, std::path::PathBuf, String) {
    let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
    runtime.configure_agent_observations(crate::test_agent_observation_transport(root.clone()));
    import_pull_request_task(&mut runtime, &root, &project, Some(HEAD_A));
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
                model: Some("haiku".into()),
                permission: Some("acceptEdits".into()),
                reasoning: Some("low".into()),
                kickoff_message: None,
            },
            revision,
        )
        .unwrap();
    let mut playbook = runtime
        .store
        .playbook_for_project(&project)
        .unwrap()
        .clone();
    playbook.revision += 1;
    for milestone in &mut playbook.milestones {
        milestone.team_agent_id = agent_id.map(str::to_owned);
        milestone.evaluator_models = Some(termloop_domain::PlaybookStepEvaluatorModels {
            claude_model: Some("fable".into()),
            codex_model: Some("gpt-5.5".into()),
        });
    }
    let revision = runtime.state_revision();
    runtime
        .store
        .set_playbook_configuration(&runtime.write_authority, playbook, revision)
        .unwrap();
    (runtime, root, project)
}

fn claim(
    runtime: &mut CoreRuntime,
    project: &str,
) -> crate::companion_integrations::tracker_runtime::StewardRoutineClaim {
    runtime
        .claim_next_playbook_step_or_idle(
            project,
            "evaluation-check".into(),
            termloop_platform::current_epoch_ms(),
        )
        .unwrap()
}

fn launch(runtime: &mut CoreRuntime, project: &str) -> PlaybookEvaluationLaunch {
    let claim = claim(runtime, project);
    crate::runtime::playbook_evaluation::workspace::tests::lease_for_test(runtime, &claim);
    runtime.plan_playbook_evaluation(&claim).unwrap()
}

fn delivered(plan: &super::AgentLaunchPlan) -> LaunchPayload {
    let (observation, mcp) = super::preview_transport_bindings(plan);
    if plan.playbook_fixer_context.is_some() {
        return super::playbook_fixer::playbook_fixer_launch(
            plan,
            termloop_invocation::AgentConversationLaunch::Fresh { resume_ref: None },
            observation,
            mcp.unwrap(),
        )
        .unwrap();
    }
    if plan.agent_work_context.is_some() {
        return super::agent_work::agent_work_launch(
            plan,
            termloop_invocation::AgentConversationLaunch::Fresh { resume_ref: None },
            observation,
            mcp.unwrap(),
        )
        .unwrap();
    }
    if plan.environment_setup_context.is_some() {
        return super::environment_setup::environment_setup_launch(
            plan,
            termloop_invocation::AgentConversationLaunch::Fresh { resume_ref: None },
            observation,
            mcp.unwrap(),
        )
        .unwrap();
    }
    if plan.step_helper_context.is_some() {
        return super::step_helper::step_helper_launch(
            plan,
            termloop_invocation::AgentConversationLaunch::Fresh { resume_ref: None },
            observation,
            mcp.unwrap(),
        )
        .unwrap();
    }
    if matches!(plan.mcp_role, super::AgentMcpRole::OutsideAction { .. }) {
        return super::outside_action::outside_action_launch(
            plan,
            termloop_invocation::AgentConversationLaunch::Fresh { resume_ref: None },
            observation,
            mcp.unwrap(),
        )
        .unwrap();
    }
    if matches!(plan.mcp_role, super::AgentMcpRole::ProductOwner { .. }) {
        return super::product_owner::product_owner_launch(plan, observation, mcp.unwrap())
            .unwrap();
    }
    if matches!(plan.mcp_role, super::AgentMcpRole::WorkflowAssistant { .. }) {
        return super::workflow_assistant::workflow_assistant_launch(
            plan,
            super::launch_conversation(None, None, plan.resume_ref.as_ref()),
            observation,
            mcp.unwrap(),
        )
        .unwrap();
    }
    super::playbook_evaluation::playbook_evaluator_launch(
        plan,
        termloop_invocation::AgentConversationLaunch::Fresh { resume_ref: None },
        observation,
        mcp.unwrap(),
        false,
    )
    .unwrap()
}

/// What tests outside this module read of a planned evaluator.
pub(crate) struct PlannedEvaluator {
    pub(crate) session_id: String,
    pub(crate) permission: String,
    pub(crate) headless: bool,
    pub(crate) launch: LaunchPayload,
}

pub(crate) fn planned_evaluator(plan: &super::AgentLaunchPlan) -> PlannedEvaluator {
    PlannedEvaluator {
        session_id: plan.session_id.clone(),
        permission: plan
            .interactive_options
            .as_ref()
            .unwrap()
            .permission
            .clone(),
        headless: plan.runs_headless(),
        launch: delivered(plan),
    }
}

fn wait_reason(runtime: &mut CoreRuntime, project: &str) -> Value {
    let claim = claim(runtime, project);
    // A step whose agent cannot run takes no workspace from the pool.
    assert!(matches!(
        runtime.lease_evaluation_workspace(&claim).unwrap(),
        crate::runtime::playbook_evaluation::workspace::EvaluationWorkspaceStep::NotNeeded
    ));
    let PlaybookEvaluationLaunch::Skipped(result) =
        runtime.plan_playbook_evaluation(&claim).unwrap()
    else {
        panic!("another agent must not stand in for the named one");
    };
    assert!(runtime.store.playbook_evaluations().is_empty());
    result["evaluation"]["reason"].clone()
}

#[test]
fn a_step_runs_as_the_team_agent_it_names() {
    for (provider, model) in [("claude", "sonnet"), ("codex", "gpt-6-sol")] {
        let (mut runtime, root, project) = runtime_with_step_agent(Some("pr-reviewer"));
        runtime
            .handle(
                "teamAgent.update",
                json!({
                    "id": "pr-reviewer",
                    "name": "Careful Reviewer",
                    "description": "Reviews",
                    "instructions": "Look at the {{migration}} first.",
                    "provider": provider,
                    "model": model,
                    "reasoning": "high",
                    "expectedRevision": 0,
                }),
            )
            .unwrap();
        let PlaybookEvaluationLaunch::Fresh { plan, .. } = launch(&mut runtime, &project) else {
            panic!("the step starts its agent");
        };
        assert_eq!(plan.agent_id, provider);
        let selection = plan.interactive_options.as_ref().unwrap();
        assert_eq!(
            (
                selection.model.as_str(),
                selection.permission.as_str(),
                selection.reasoning.as_str()
            ),
            (model, "plan", "high")
        );
        assert!(plan.runs_headless_playbook_evaluator());
        let launch = delivered(&plan);
        assert!(
            launch
                .args()
                .windows(2)
                .any(|pair| pair == ["--model", model])
        );
        let prompt = launch.delivered_prompt().unwrap();
        assert!(prompt.contains("that agent: Careful Reviewer."));
        assert!(prompt.contains("Look at the {{migration}} first."));
        let record = &runtime.store.playbook_evaluations()[0];
        assert_eq!(record.team_agent_id.as_deref(), Some("pr-reviewer"));
        assert_eq!(
            (record.agent_id.as_str(), record.model.as_str()),
            (provider, model)
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_step_without_a_team_agent_follows_the_project_as_before() {
    let (mut runtime, root, project) = runtime_with_step_agent(None);
    let PlaybookEvaluationLaunch::Fresh { plan, .. } = launch(&mut runtime, &project) else {
        panic!("the Task automation agent evaluates");
    };
    assert_eq!(plan.agent_id, "claude");
    let selection = plan.interactive_options.as_ref().unwrap();
    // The step's own model over the automation model, as before Team agents.
    assert_eq!(
        (
            selection.model.as_str(),
            selection.permission.as_str(),
            selection.reasoning.as_str()
        ),
        ("fable", "plan", "low")
    );
    assert!(
        !delivered(&plan)
            .delivered_prompt()
            .unwrap()
            .contains("Team agent")
    );
    assert!(
        runtime.store.playbook_evaluations()[0]
            .team_agent_id
            .is_none()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_missing_or_unrunnable_team_agent_is_a_typed_wait() {
    let (mut runtime, root, project) = runtime_with_step_agent(Some("agent-gone"));
    assert_eq!(
        wait_reason(&mut runtime, &project),
        team_agents::TEAM_AGENT_MISSING
    );
    std::fs::remove_dir_all(root).unwrap();

    let (mut runtime, root, project) = runtime_with_step_agent(Some("pr-reviewer"));
    let mut transport = crate::test_agent_observation_transport(root.clone());
    transport
        .agents
        .get_mut("claude")
        .unwrap()
        .mcp_http_supported = false;
    runtime.configure_agent_observations(transport);
    assert_eq!(
        wait_reason(&mut runtime, &project),
        team_agents::TEAM_AGENT_UNAVAILABLE
    );
    std::fs::remove_dir_all(root).unwrap();
}

const QUERY: &str = "mcp__claude_ai_Logs__query";

fn allow(runtime: &mut CoreRuntime, tools: &[&str]) {
    let revision = runtime.allowed_outside_tools()["revision"].clone();
    runtime
        .handle(
            "outsideTool.update",
            json!({"allowed": tools, "expectedRevision": revision}),
        )
        .unwrap();
}

/// The same with a deciding agent that reads a log service.
fn runtime_with_outside_agent() -> (CoreRuntime, std::path::PathBuf, String) {
    let (mut runtime, root, project) = runtime_with_step_agent(Some("pr-reviewer"));
    allow(&mut runtime, &[QUERY]);
    runtime
        .handle(
            "teamAgent.update",
            json!({
                "id": "pr-reviewer", "name": "Usage Checker", "description": "Looks at logs",
                "instructions": "Look for calls.", "provider": "claude", "model": null,
                "reasoning": null, "outsideTools": [QUERY], "expectedRevision": 0,
            }),
        )
        .unwrap();
    (runtime, root, project)
}

#[test]
fn a_deciding_agent_is_launched_with_its_allowed_outside_tools_only() {
    let (mut runtime, root, project) = runtime_with_outside_agent();
    let PlaybookEvaluationLaunch::Fresh { plan, .. } = launch(&mut runtime, &project) else {
        panic!("the step starts its agent");
    };
    let launch = delivered(&plan);
    let args = launch.args();
    assert!(args.iter().any(|argument| argument == "--setting-sources="));
    assert!(
        !args
            .iter()
            .any(|argument| argument == "--strict-mcp-config")
    );
    let outside = args
        .iter()
        .find(|argument| argument.contains("playbook_evaluation_read,"))
        .unwrap()
        .split(',')
        .filter(|rule| rule.starts_with("mcp__") && !rule.starts_with("mcp__termloop_next__"))
        .collect::<Vec<_>>();
    assert_eq!(outside, [QUERY]);
    assert!(launch.delivered_prompt().unwrap().contains(QUERY));

    // Checked once more right before it starts.
    runtime.revalidate_playbook_evaluator_launch(&plan).unwrap();
    allow(&mut runtime, &[]);
    assert!(runtime.revalidate_playbook_evaluator_launch(&plan).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_step_waits_while_a_tool_of_its_agent_is_not_allowed_and_goes_on_once_it_is() {
    let (mut runtime, root, project) = runtime_with_outside_agent();
    allow(&mut runtime, &[]);
    assert_eq!(
        wait_reason(&mut runtime, &project),
        team_agents::OUTSIDE_TOOL_NOT_ALLOWED
    );
    assert!(claim(&mut runtime, &project).capability.is_none());
    // Allowing something else changes nothing; allowing the tool asks again.
    allow(&mut runtime, &["mcp__claude_ai_Chat__send_message", QUERY]);
    assert!(matches!(
        launch(&mut runtime, &project),
        PlaybookEvaluationLaunch::Fresh { .. }
    ));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_deciding_agent_gets_exact_tools_of_its_service_or_reports_a_technical_error() {
    use crate::outside_services::tests::{DELETE, QUERY as LOGS, account};
    let (mut runtime, root, project) = runtime_with_step_agent(Some("pr-reviewer"));
    let agent = json!({
        "id": "pr-reviewer", "name": "Usage Checker", "description": "Looks at logs",
        "instructions": "Look for calls.", "provider": "claude", "model": null,
        "reasoning": null, "outsideServices": ["New Logs"], "expectedRevision": 0,
    });
    runtime
        .handle(
            "outsideTool.update",
            json!({"allowed": [], "allowedServices": ["New Logs"], "expectedRevision": 0}),
        )
        .unwrap();
    runtime.handle("teamAgent.update", agent).unwrap();
    runtime.note_outside_services(Ok(account("needs-auth")), 1);
    let error = |runtime: &CoreRuntime| {
        let steps = runtime
            .playbook_runtime(json!({"projectId": project}))
            .unwrap();
        steps["steps"][0]["progress"][0].clone()
    };
    // The reason clients know, and the error with the service's name.
    assert_eq!(
        wait_reason(&mut runtime, &project),
        team_agents::TEAM_AGENT_UNAVAILABLE
    );
    let row = error(&runtime);
    assert_eq!(row["verdict"], "waiting");
    assert_eq!(row["technicalError"]["needs"], "New Logs");
    assert!(
        row["technicalError"]["message"]
            .as_str()
            .unwrap()
            .contains("New Logs")
    );
    let task = row["taskId"].clone();

    // It is connected, and an admin asks again.
    assert!(claim(&mut runtime, &project).capability.is_none());
    runtime.note_outside_services(Ok(account("connected")), 2);
    let step = runtime.playbook_value(&project).unwrap()["milestones"][0]["id"].clone();
    runtime
        .handle(
            "playbook.checkAgain",
            json!({"projectId": project, "taskId": task, "milestoneId": step}),
        )
        .unwrap();
    let PlaybookEvaluationLaunch::Fresh { plan, .. } = launch(&mut runtime, &project) else {
        panic!("the step starts its agent");
    };
    let arguments = delivered(&plan).args().join(" ");
    assert!(arguments.contains(LOGS) && arguments.contains(DELETE));
    assert!(!arguments.contains("New_Logs__*"));
    runtime.revalidate_playbook_evaluator_launch(&plan).unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
