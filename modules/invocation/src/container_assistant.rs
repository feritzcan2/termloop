//! The launch of the agent that knows the server's container engine. It runs
//! like the workflow assistant, once per message and unattended, with even
//! less: TermLoop's own reading tools and nothing else. It has no shell and
//! no way to read a file, and stands in an empty folder.

use super::*;

pub(super) const CONTAINER_ASSISTANT_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.container-assistant",
    version: 3,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.container-assistant.md"),
};

pub(super) const CONTAINER_ASSISTANT_NEXT_MESSAGE_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.container-assistant-next-message",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.container-assistant-next-message.md"
    ),
};

/// Of the instructions a conversation begins with. One that began with others
/// is not continued.
pub const CONTAINER_ASSISTANT_INSTRUCTIONS_VERSION: u32 = CONTAINER_ASSISTANT_TEMPLATE.version;

/// The only MCP tools it may call. None changes anything.
pub const CONTAINER_ASSISTANT_MCP_TOOLS: [&str; 7] = [
    "container_help_read",
    "container_projects_read",
    "container_runs_read",
    "container_run_read",
    "container_timeline_read",
    "container_warnings_read",
    "container_help_reply",
];

/// A print run needs one tool of its own. This one only loads the others.
const CLAUDE_TOOLS: [&str; 1] = [outside_action::TOOL_SEARCH];
const CLAUDE_DENIED: [&str; 9] = [
    "Bash",
    "Read",
    "Grep",
    "Glob",
    "Edit",
    "Write",
    "NotebookEdit",
    "WebFetch",
    "WebSearch",
];

/// Only Claude: the unattended run of the others has a shell that reads the
/// computer's files.
pub fn container_assistant_headless(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
) -> Result<LaunchPayload, InvocationError> {
    let template = if workflow_assistant::resumes(&conversation) {
        &CONTAINER_ASSISTANT_NEXT_MESSAGE_TEMPLATE
    } else {
        &CONTAINER_ASSISTANT_TEMPLATE
    };
    assistant::validate_template_asset(template)?;
    let delivered = template.body().trim_end().to_owned();
    without_a_shell(
        agent_id,
        cwd,
        selection,
        conversation,
        observation,
        mcp,
        &CONTAINER_ASSISTANT_MCP_TOOLS,
        (template, &delivered, "Docker setup"),
    )
}

/// How long such a run waits for one answer. A command runs for longer than
/// the five minutes Claude waits by itself, and a submission until the server
/// has repeated all of its commands, which the total time of a run bounds.
const ANSWER_SECONDS: u32 =
    playbook_evaluation::command_answer_seconds(termloop_domain::RUN_TOTAL_MAX_SECONDS);

/// A run whose only tools are the ones of TermLoop that are named here.
#[allow(clippy::too_many_arguments)]
pub(super) fn without_a_shell(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    tools: &[&str],
    (template, delivered, title): (&PromptTemplate, &str, &'static str),
) -> Result<LaunchPayload, InvocationError> {
    if agent_id != "claude" {
        return Err(InvocationError::UnsupportedAgent(agent_id.to_owned()));
    }
    let mut resolved = playbook_evaluation::resolve_headless_manifest_with(
        termloop_launch::ClaudePrintPolicy {
            tools: &CLAUDE_TOOLS,
            allowed_rules: &CLAUDE_TOOLS,
            denied_rules: &CLAUDE_DENIED,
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
        tools,
        Some(ANSWER_SECONDS),
        &[],
    )?;
    resolved.positional_message(
        delivered,
        format!("resources/prompts/{}.md", template.id),
        title,
    )?;
    resolved.add_binding("assistantTemplateRef", template.id);
    resolved.add_binding("assistantTemplateVersion", template.version.to_string());
    resolved.set_provenance_content(delivered);
    Ok(resolved.into_payload())
}
