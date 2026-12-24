//! The launch of the workflow assistant. It runs as unattended and read-only
//! as an agent that judges a step, in the Project's own checkout, with less:
//! its two tools read the conversation and answer it, and it reaches neither
//! the network nor Git's remotes. What it is to answer comes through its tool,
//! never through its arguments.

use super::*;

pub(super) const WORKFLOW_ASSISTANT_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.workflow-assistant",
    version: 15,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.workflow-assistant.md"),
};

/// All a continued conversation is told: its instructions are in it already.
pub(super) const WORKFLOW_ASSISTANT_NEXT_MESSAGE_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.workflow-assistant-next-message",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.workflow-assistant-next-message.md"
    ),
};

/// Of the instructions a conversation begins with. One that began with others
/// is not continued.
pub const WORKFLOW_ASSISTANT_INSTRUCTIONS_VERSION: u32 = WORKFLOW_ASSISTANT_TEMPLATE.version;

pub(super) const WRITE_MISSING_TESTS_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.job.write-missing-tests",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.job.write-missing-tests.md"),
};

pub(super) const FIX_THE_PROBLEM_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.job.fix-the-problem",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.job.fix-the-problem.md"),
};

pub(super) const OPEN_A_FIX_PULL_REQUEST_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.job.open-a-fix-pull-request",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.job.open-a-fix-pull-request.md"
    ),
};

/// The only MCP tools the assistant may call. Neither changes anything.
pub const WORKFLOW_ASSISTANT_MCP_TOOLS: [&str; 2] =
    ["workflow_assistant_read", "workflow_assistant_reply"];

/// Beside reading files in the checkout, only the wait for its tools.
const CLAUDE_ALLOWED: [&str; 1] = ["Bash(sleep 5)"];

/// Refused beside everything a judging agent is refused.
const CLAUDE_DENIED: [&str; 4] = [
    "Bash(git *)",
    "Bash(gh *)",
    "Read(**/.env*)",
    "Read(**/*.pem)",
];

/// The instructions of a built-in Job that makes an agent do something.
pub struct BuiltInJobInstructions {
    pub write_missing_tests: &'static str,
    pub fix_the_problem: &'static str,
    pub open_a_fix_pull_request: &'static str,
}

pub fn built_in_job_instructions() -> BuiltInJobInstructions {
    BuiltInJobInstructions {
        write_missing_tests: team_agent::default_instructions(&WRITE_MISSING_TESTS_TEMPLATE),
        fix_the_problem: team_agent::default_instructions(&FIX_THE_PROBLEM_TEMPLATE),
        open_a_fix_pull_request: team_agent::default_instructions(
            &OPEN_A_FIX_PULL_REQUEST_TEMPLATE,
        ),
    }
}

/// Whether the launch goes on with an earlier conversation.
pub(super) fn resumes(conversation: &AgentConversationLaunch<'_>) -> bool {
    match conversation {
        AgentConversationLaunch::WithAccount { conversation, .. } => resumes(conversation),
        conversation => matches!(conversation, AgentConversationLaunch::Resume { .. }),
    }
}

pub fn workflow_assistant_headless(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
) -> Result<LaunchPayload, InvocationError> {
    let template = if resumes(&conversation) {
        &WORKFLOW_ASSISTANT_NEXT_MESSAGE_TEMPLATE
    } else {
        &WORKFLOW_ASSISTANT_TEMPLATE
    };
    assistant::validate_template_asset(template)?;
    let delivered = template.body().trim_end().to_owned();
    let denied = playbook_evaluation::PLAYBOOK_EVALUATOR_HEADLESS_CLAUDE_DENIED
        .into_iter()
        .chain(CLAUDE_DENIED)
        .collect::<Vec<_>>();
    let mut resolved = playbook_evaluation::resolve_headless_manifest_with(
        termloop_launch::ClaudePrintPolicy {
            tools: &playbook_evaluation::PLAYBOOK_EVALUATOR_HEADLESS_CLAUDE_TOOLS,
            allowed_rules: &CLAUDE_ALLOWED,
            denied_rules: &denied,
            may_resume: true,
            may_fork: false,
        },
        agent_id,
        cwd,
        selection,
        conversation,
        observation,
        mcp,
        false,
        &WORKFLOW_ASSISTANT_MCP_TOOLS,
        None,
        &[],
    )?;
    resolved.positional_message(
        &delivered,
        format!("resources/prompts/{}.md", template.id),
        "Workflow assistant",
    )?;
    resolved.add_binding("assistantTemplateRef", template.id);
    resolved.add_binding("assistantTemplateVersion", template.version.to_string());
    resolved.set_provenance_content(&delivered);
    Ok(resolved.into_payload())
}
