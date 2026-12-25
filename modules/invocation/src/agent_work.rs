//! The launch of an agent that does work a person or a workflow asked for. It runs exactly
//! as unattended and read-only on the server as the agent that fixes a step's
//! finding, with the same tools: the change is made in its container, and
//! TermLoop commits it.

use super::*;

pub(super) const AGENT_WORK_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.agent-work",
    version: 5,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.agent-work.md"),
};

pub(super) const AGENT_WORK_TEAM_AGENT_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.agent-work-team-agent",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.agent-work-team-agent.md"
    ),
};

pub(super) const AGENT_WORK_WORKFLOW_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.agent-work-workflow",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.agent-work-workflow.md"),
};

pub(super) const AGENT_WORK_REQUEST_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.agent-work-request",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.agent-work-request.md"),
};

pub(super) const AGENT_WORK_CAUSE_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.agent-work-cause",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.agent-work-cause.md"),
};

/// The answer of a workflow's step that asked for work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentWorkAnswer {
    pub step: String,
    pub yes: bool,
    pub pull_request: u64,
    pub commit: String,
    /// What the step's judge wrote. Untrusted.
    pub evidence: String,
    /// The agent finds the cause first, and changes nothing when the pull
    /// request is not it.
    pub finds_cause: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentWorkContext {
    /// Untrusted text of whoever asked.
    pub title: String,
    pub instructions: String,
    pub base_branch: String,
    pub checkout_commit: String,
    pub team_agent: PlaybookEvaluatorTeamAgent,
    pub run_environment: PlaybookEvaluatorRunEnvironment,
    pub repository_rules: RepositoryRules,
    /// As for an evaluator: whether the server's own `gh` login may be used.
    pub github_cli: bool,
    /// Project configuration.
    pub protected_paths: Vec<String>,
    pub files_max: usize,
    pub file_max_bytes: usize,
    /// Only for work a workflow asked for.
    pub answered: Option<AgentWorkAnswer>,
    /// Only for an approved request: the definition to build.
    pub approved: Option<termloop_domain::AgentWorkRequest>,
    /// What earlier runs of the same action taught.
    pub way: Option<ToldStepWay>,
}

/// The names of the asset's values, in the order it uses them.
const VALUES: [&str; 21] = [
    "checkout_commit",
    "base_branch",
    "request",
    "storage",
    "memory_mb",
    "folder_mb",
    "disk_mb",
    "cache",
    "network",
    "allowed_hosts",
    "architecture",
    "command_seconds",
    "commands_max",
    "setup_status",
    "setup_results",
    "proved_commands",
    "proved_advice",
    "known_failures",
    "protected_paths",
    "files_max",
    "file_kb",
];

#[allow(clippy::too_many_arguments)]
pub fn agent_work_headless(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    context: &AgentWorkContext,
) -> Result<LaunchPayload, InvocationError> {
    if !termloop_domain::valid_agent_work_title(&context.title)
        || !termloop_domain::valid_agent_work_instructions(&context.instructions)
        || !termloop_domain::valid_tracked_branch_name(&context.base_branch)
        || !termloop_domain::valid_commit_oid(&context.checkout_commit)
        || !playbook_fixer::may_be_listed(&context.protected_paths)
    {
        return Err(InvocationError::InvalidPromptBinding);
    }
    // One line of JSON: nothing in it can end the block it stands in.
    let request = serde_json::to_string(&serde_json::json!({
        "title": context.title,
        "instructions": context.instructions,
    }))
    .expect("strings serialize");
    let (run, _) = run_environment::bind_run_environment(&context.run_environment)?;
    let values = [
        ("checkout_commit", context.checkout_commit.clone()),
        ("base_branch", context.base_branch.replace('`', "'")),
        ("request", request),
        ("protected_paths", context.protected_paths.join("\n")),
        ("files_max", context.files_max.to_string()),
        ("file_kb", (context.file_max_bytes / 1_024).to_string()),
    ]
    .into_iter()
    .chain(run)
    .collect::<Vec<_>>();
    let mut sections = Vec::new();
    if let Some(answered) = &context.answered {
        if !termloop_domain::valid_commit_oid(&answered.commit)
            || answered.evidence.len() > termloop_domain::AGENT_WORK_EVIDENCE_MAX_BYTES
        {
            return Err(InvocationError::InvalidPromptBinding);
        }
        let quoted = serde_json::to_string(&serde_json::json!({
            "step": answered.step,
            "answer": if answered.yes { "yes" } else { "no" },
            "pullRequest": answered.pull_request,
            "commit": answered.commit,
            "evidence": answered.evidence,
        }))
        .expect("strings serialize");
        sections.push((&AGENT_WORK_WORKFLOW_TEMPLATE, vec![("answered", quoted)]));
        if answered.finds_cause {
            sections.push((&AGENT_WORK_CAUSE_TEMPLATE, Vec::new()));
        }
    }
    if let Some(approved) = &context.approved {
        if !approved.is_valid() {
            return Err(InvocationError::InvalidPromptBinding);
        }
        let definition = serde_json::to_string(&serde_json::json!({
            "title": approved.title,
            "goal": approved.goal,
            "acceptanceCriteria": approved.acceptance_criteria,
            "outOfScope": approved.out_of_scope,
            "notes": approved.notes,
        }))
        .expect("strings serialize");
        sections.push((
            &AGENT_WORK_REQUEST_TEMPLATE,
            vec![("definition", definition)],
        ));
    }
    sections.extend(step_helper::step_way_section(context.way.as_ref()));
    sections.extend(run_environment::unbuilt_section(&context.run_environment));
    playbook_fixer::unattended_change_launch(
        agent_id,
        cwd,
        selection,
        conversation,
        observation,
        mcp,
        playbook_fixer::ChangePrompt {
            template: &AGENT_WORK_TEMPLATE,
            team_agent_template: &AGENT_WORK_TEAM_AGENT_TEMPLATE,
            names: &VALUES,
            values,
            pull_request: None,
            github_cli: context.github_cli,
            review_feedback: None,
            team_agent: &context.team_agent,
            job: None,
            sections,
            repository_rules: &context.repository_rules,
            command_timeout_seconds: context.run_environment.command_timeout_seconds,
            label: "Agent work",
        },
    )
}
