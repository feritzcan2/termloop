use super::*;

pub(super) const PLAYBOOK_EVALUATOR_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-evaluator",
    version: 12,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.playbook-evaluator.md"),
};

pub(super) const PLAYBOOK_EVALUATOR_RETRY_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-evaluator-retry",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-evaluator-retry.md"
    ),
};

pub(super) const PLAYBOOK_EVALUATOR_TASK_CONTEXT_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-evaluator-task-context",
    version: 2,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-evaluator-task-context.md"
    ),
};

/// The Task brief is shown up to this many bytes; the scoped read carries the
/// whole Task.
pub const PLAYBOOK_EVALUATOR_TASK_BRIEF_MAX_BYTES: usize = 4 * 1024;
const PLAYBOOK_EVALUATOR_TASK_VALUE_MAX_BYTES: usize = 2 * 1024;
const PLAYBOOK_EVALUATOR_COMPLETE_WHEN_MAX_BYTES: usize = 16 * 1024;

/// What a fresh evaluator of a Task without its own Agent is told about the
/// Task. The step title and completion rule are Project configuration; every
/// other value comes from the pull request or repository and is rendered as
/// an untrusted JSON string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookEvaluatorTaskContext {
    pub milestone_title: String,
    pub complete_when: String,
    pub task_title: String,
    pub task_brief: Option<String>,
    pub branch: Option<String>,
    pub pull_request_reference: Option<String>,
    pub pull_request_url: Option<String>,
    /// The pull request head commit the evaluator checks, when known.
    pub pull_request_head_commit: Option<String>,
}

/// The one visible reminder sent to an evaluator whose turn ended while its
/// evaluation was still open, typically because its first turn started before
/// the TermLoop MCP server connected.
pub fn playbook_evaluator_retry_prompt() -> Result<AskToTerminalPrompt, InvocationError> {
    let template = &PLAYBOOK_EVALUATOR_RETRY_TEMPLATE;
    assistant::validate_template_asset(template)?;
    terminal_prompt(template, Vec::new(), bind_ordered(template.body(), &[])?)
}

#[allow(clippy::too_many_arguments)]
pub fn playbook_evaluator_for_conversation(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    managed_worktree: bool,
) -> Result<LaunchPayload, InvocationError> {
    let template = &PLAYBOOK_EVALUATOR_TEMPLATE;
    let mut resolved = resolve_evaluator_manifest(
        agent_id,
        cwd,
        selection,
        conversation,
        observation,
        mcp,
        managed_worktree,
    )?;
    resolved.positional_message(
        template.body(),
        "resources/prompts/builtin.agent.playbook-evaluator.md",
        "Task Playbook evaluation",
    )?;
    resolved.set_provenance_content(template.body());
    Ok(resolved.into_payload())
}

/// A fresh evaluator for a Task without its own Agent: the evaluator
/// instructions followed by the Task context such an Agent would have known.
/// The launch keeps the evaluator template as its provenance, so Core still
/// recognizes and scopes the Session as an evaluator.
#[allow(clippy::too_many_arguments)]
pub fn playbook_evaluator_with_task_context(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    managed_worktree: bool,
    context: &PlaybookEvaluatorTaskContext,
) -> Result<LaunchPayload, InvocationError> {
    let (bindings, rendered) = bind_task_context(context)?;
    let template = &PLAYBOOK_EVALUATOR_TEMPLATE;
    let delivered = format!("{}\n\n{rendered}", template.body().trim_end());
    let mut resolved = resolve_evaluator_manifest(
        agent_id,
        cwd,
        selection,
        conversation,
        observation,
        mcp,
        managed_worktree,
    )?;
    let context_template = &PLAYBOOK_EVALUATOR_TASK_CONTEXT_TEMPLATE;
    resolved.positional_message(
        &delivered,
        format!(
            "resources/prompts/{}.md + resources/prompts/{}.md",
            template.id, context_template.id
        ),
        "Task Playbook evaluation",
    )?;
    resolved.set_bindings(bindings);
    resolved.add_binding("contextTemplateRef", context_template.id);
    resolved.add_binding(
        "contextTemplateVersion",
        context_template.version.to_string(),
    );
    resolved.set_provenance_content(&delivered);
    Ok(resolved.into_payload())
}

fn resolve_evaluator_manifest(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    managed_worktree: bool,
) -> Result<ResolvedLaunchManifest, InvocationError> {
    resolve_launch_manifest_with_attachments_and_codex_project_trust(
        agent_id,
        cwd,
        &PLAYBOOK_EVALUATOR_TEMPLATE,
        &selection.model,
        &selection.permission,
        &selection.reasoning,
        None,
        conversation,
        observation,
        Some(mcp),
        None,
        None,
        &[],
        if managed_worktree {
            CodexProjectTrust::ManagedWorkspace
        } else {
            CodexProjectTrust::Inherit
        },
    )
}

/// Binds the Task context. Project configuration is bound as written;
/// untrusted values are bounded and JSON-encoded, so none of them can end its
/// own line or pose as TermLoop's instructions.
fn bind_task_context(
    context: &PlaybookEvaluatorTaskContext,
) -> Result<(Vec<(String, String)>, String), InvocationError> {
    let milestone_title = context.milestone_title.trim();
    let complete_when = context.complete_when.trim();
    if milestone_title.is_empty()
        || complete_when.is_empty()
        || milestone_title.len() > PLAYBOOK_EVALUATOR_TASK_VALUE_MAX_BYTES
        || complete_when.len() > PLAYBOOK_EVALUATOR_COMPLETE_WHEN_MAX_BYTES
        || milestone_title.chars().any(char::is_control)
        || complete_when
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
    {
        return Err(InvocationError::InvalidPromptBinding);
    }
    let untrusted = |value: Option<&str>, max_bytes: usize| -> String {
        value.map_or_else(
            || "null".to_owned(),
            |value| {
                serde_json::to_string(bounded(value.trim(), max_bytes))
                    .expect("a string serializes")
            },
        )
    };
    let bindings = [
        ("milestone_title", milestone_title.to_owned()),
        ("complete_when", complete_when.to_owned()),
        (
            "task_title",
            untrusted(
                Some(&context.task_title),
                PLAYBOOK_EVALUATOR_TASK_VALUE_MAX_BYTES,
            ),
        ),
        (
            "task_brief",
            untrusted(
                context
                    .task_brief
                    .as_deref()
                    .filter(|b| !b.trim().is_empty()),
                PLAYBOOK_EVALUATOR_TASK_BRIEF_MAX_BYTES,
            ),
        ),
        (
            "branch",
            untrusted(
                context.branch.as_deref(),
                PLAYBOOK_EVALUATOR_TASK_VALUE_MAX_BYTES,
            ),
        ),
        (
            "pull_request_reference",
            untrusted(
                context.pull_request_reference.as_deref(),
                PLAYBOOK_EVALUATOR_TASK_VALUE_MAX_BYTES,
            ),
        ),
        (
            "pull_request_url",
            untrusted(
                context.pull_request_url.as_deref(),
                PLAYBOOK_EVALUATOR_TASK_VALUE_MAX_BYTES,
            ),
        ),
        (
            "pull_request_head_commit",
            untrusted(
                context.pull_request_head_commit.as_deref(),
                PLAYBOOK_EVALUATOR_TASK_VALUE_MAX_BYTES,
            ),
        ),
    ];
    let template = &PLAYBOOK_EVALUATOR_TASK_CONTEXT_TEMPLATE;
    assistant::validate_template_asset(template)?;
    let ordered = bindings
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect::<Vec<_>>();
    let rendered = bind_ordered(template.body(), &ordered)?;
    Ok((
        bindings
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
        rendered.trim_end().to_owned(),
    ))
}

/// `value` cut to at most `max_bytes` on a character boundary.
fn bounded(value: &str, max_bytes: usize) -> &str {
    if value.len() <= max_bytes {
        return value;
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}
