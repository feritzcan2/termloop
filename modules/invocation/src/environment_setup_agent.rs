//! The launch of the agent that works out how a repository is built. Like the
//! container assistant it has no shell and no file of the server, and stands
//! in an empty folder; its commands run in a container of their own, through
//! TermLoop's tools.

use serde::Serialize;

use super::*;

pub(super) const ENVIRONMENT_SETUP_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.environment-setup",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.environment-setup.md"),
};

/// The only MCP tools it may call.
pub const ENVIRONMENT_SETUP_MCP_TOOLS: [&str; 2] = ["environment_command", "environment_submit"];

const ATTEMPT_OUTPUT_MAX_BYTES: usize = 3 * 1_024;

/// What it is told of its container and of what failed before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentSetupContext {
    pub commands_max: u32,
    pub command_minutes: u32,
    pub total_minutes: u32,
    pub attempts: Vec<EnvironmentSetupAttempt>,
}

/// Its text comes from the repository and is only ever quoted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentSetupAttempt {
    pub failure: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

/// Only Claude, as with the container assistant: the others' unattended run
/// has a shell on the server.
pub fn environment_setup_headless(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    context: &EnvironmentSetupContext,
) -> Result<LaunchPayload, InvocationError> {
    let template = &ENVIRONMENT_SETUP_TEMPLATE;
    assistant::validate_template_asset(template)?;
    let attempts = context
        .attempts
        .iter()
        .map(|attempt| {
            serde_json::to_string(&EnvironmentSetupAttempt {
                output: attempt
                    .output
                    .as_deref()
                    .map(|output| ci_results::clean_tail(output, ATTEMPT_OUTPUT_MAX_BYTES)),
                ..attempt.clone()
            })
            .expect("strings serialize")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let bindings = [
        ("command_minutes", context.command_minutes.to_string()),
        ("commands_max", context.commands_max.to_string()),
        ("total_minutes", context.total_minutes.to_string()),
        ("attempts", attempts),
    ];
    let ordered = bindings
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect::<Vec<_>>();
    let delivered = bind_ordered(template.body(), &ordered)?
        .trim_end()
        .to_owned();
    container_assistant::without_a_shell(
        agent_id,
        cwd,
        selection,
        conversation,
        observation,
        mcp,
        &ENVIRONMENT_SETUP_MCP_TOOLS,
        (template, &delivered, "Environment setup"),
    )
}
