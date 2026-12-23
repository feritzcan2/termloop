//! The launch of an agent that does work a person asked for. It runs exactly
//! as unattended and read-only on the server as the agent that fixes a step's
//! finding, with the same tools: the change is made in its container, and
//! TermLoop commits it.

use super::*;

pub(super) const AGENT_WORK_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.agent-work",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.agent-work.md"),
};

pub(super) const AGENT_WORK_TEAM_AGENT_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.agent-work-team-agent",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.agent-work-team-agent.md"
    ),
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentWorkContext {
    /// Untrusted text of whoever asked.
    pub title: String,
    pub instructions: String,
    pub base_branch: String,
    pub checkout_commit: String,
    pub team_agent: PlaybookEvaluatorTeamAgent,
    pub run_environment: PlaybookEvaluatorRunEnvironment,
    /// As for an evaluator: whether the server's own `gh` login may be used.
    pub github_cli: bool,
    /// Project configuration.
    pub protected_paths: Vec<String>,
    pub files_max: usize,
    pub file_max_bytes: usize,
}

/// The names of the asset's values, in the order it uses them.
const VALUES: [&str; 17] = [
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
    "command_seconds",
    "commands_max",
    "setup_status",
    "setup_results",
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
            command_timeout_seconds: context.run_environment.command_timeout_seconds,
            label: "Agent work",
        },
    )
}
