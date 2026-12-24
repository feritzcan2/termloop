//! The launch of an agent that does something outside TermLoop once a
//! Playbook step is answered, and the one that only shows which tools its
//! account has.
//!
//! It loads the services of its own account, and has nothing else: no files,
//! no shell, no repository, one TermLoop tool that ends it, and of the
//! services exactly the tools its action names.
//!
//! One that goes on with an earlier conversation begins with a copy of it, so
//! that several can and none sees another's work. Claude finds a conversation
//! by its id from whatever folder it runs in, and takes tools, permissions,
//! settings, and the folder from this launch alone.

use super::*;

pub(super) const OUTSIDE_ACTION_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.outside-action",
    version: 2,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.outside-action.md"),
};

pub(super) const REPOSITORY_ACTION_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.repository-action",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.repository-action.md"),
};

/// Stands before either of them when the agent goes on with its own earlier
/// conversation. That one had other rules, so those of the action follow whole.
pub(super) const CONTINUED_ACTION_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.continued-action",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.continued-action.md"),
};

pub(super) const OUTSIDE_TOOL_READING_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.outside-tool-reading",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.outside-tool-reading.md"),
};

/// The only TermLoop tool such an agent has.
pub const OUTSIDE_ACTION_REPORT_TOOL: &str = "outside_action_report";

/// What one that works with the repository has beside it. Core carries each of
/// them out; the agent itself never has a shell, Git, or a credential.
pub const REPOSITORY_ACTION_TOOLS: [&str; 6] = [
    "file_read",
    "file_write",
    "file_edit",
    "git",
    "push_branch",
    "github",
];

/// The only built-in tool: it loads the others.
pub(super) const TOOL_SEARCH: &str = "ToolSearch";

/// What the agent is told. Nobody outside can write prose into any of it: the
/// instructions, the Project's name, and the step's title are an admin's, and
/// every other fact has a strict form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutsideActionContext {
    pub instructions: String,
    /// Exact names, `mcp__<service>__<tool>`.
    pub tools: Vec<String>,
    pub project: String,
    pub step: String,
    /// `yes` or `no`.
    pub answer: &'static str,
    pub number: u64,
    /// Built by TermLoop.
    pub url: String,
    pub target_branch: Option<String>,
    pub head_commit: String,
    pub author: Option<String>,
    pub tickets: Vec<String>,
    /// The developer it writes to, when its action is a message to them.
    pub recipient: Option<MessageRecipient>,
    /// For an agent that also works with the repository.
    pub repository: Option<RepositoryActionFacts>,
    /// For an agent that goes on with its own earlier conversation.
    pub earlier: Option<EarlierWork>,
}

/// What the conversation was about that an action goes on with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierWork {
    /// The step's title, an admin's words.
    pub step: String,
    /// `yes` or `no`.
    pub answer: &'static str,
    /// The pull request's head then, when it was known.
    pub commit: Option<String>,
}

/// The repository as such an agent finds it. Branch names are an admin's or
/// GitHub's default one, and commits have a strict form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryActionFacts {
    /// `owner/name` on GitHub.
    pub repository: String,
    pub followed_branches: Vec<String>,
    /// The branch the answered step stands on.
    pub step_branch: Option<String>,
    pub landed: Option<LandedChange>,
}

/// How the change came to a branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandedChange {
    pub branch: String,
    /// `merge`, `squash`, or `rebase`.
    pub how: &'static str,
    /// The oldest first.
    pub commits: Vec<String>,
}

const EVERY_FRESH_RUN: AgentConversationLaunch<'static> =
    AgentConversationLaunch::Fresh { resume_ref: None };

pub fn outside_action_headless(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    context: &OutsideActionContext,
) -> Result<LaunchPayload, InvocationError> {
    if !termloop_domain::valid_outside_action_instructions(&context.instructions)
        || (context.tools.is_empty() && context.repository.is_none())
        || context.tools.len() > termloop_domain::OUTSIDE_RUN_TOOLS_MAX
        || !context
            .tools
            .iter()
            .all(|tool| termloop_domain::valid_outside_tool(tool))
        || !termloop_domain::valid_commit_oid(&context.head_commit)
        // Told that it goes on exactly when it does.
        || context.earlier.is_some() != begins_with_a_copy(&conversation)
    {
        return Err(InvocationError::InvalidPromptBinding);
    }
    let template = if context.repository.is_some() {
        &REPOSITORY_ACTION_TEMPLATE
    } else {
        &OUTSIDE_ACTION_TEMPLATE
    };
    assistant::validate_template_asset(template)?;
    // One line of JSON: nothing in it can end the block it stands in.
    let mut facts = serde_json::json!({
        "project": context.project,
        "step": context.step,
        "answer": context.answer,
        "pullRequestNumber": context.number,
        "pullRequestUrl": context.url,
        "targetBranch": context.target_branch,
        "headCommit": context.head_commit,
        "author": context.author,
        "tickets": context.tickets,
    });
    let mut own_tools = vec![OUTSIDE_ACTION_REPORT_TOOL];
    if let Some(repository) = &context.repository {
        facts["repository"] = repository.repository.as_str().into();
        facts["followedBranches"] = repository.followed_branches.clone().into();
        facts["stepBranch"] = repository.step_branch.clone().into();
        facts["landed"] = repository
            .landed
            .as_ref()
            .map_or_else(Default::default, |landed| {
                serde_json::json!({
                    "branch": landed.branch,
                    "how": landed.how,
                    "commits": landed.commits,
                })
            });
        own_tools.extend(REPOSITORY_ACTION_TOOLS);
    }
    let facts = facts.to_string();
    let tools = context
        .tools
        .iter()
        .map(|tool| format!("`{tool}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let tools = if tools.is_empty() { "none" } else { &tools };
    let mut delivered = bind_ordered(
        template.body(),
        &[
            ("instructions", context.instructions.as_str()),
            ("facts", facts.as_str()),
            ("tools", tools),
        ],
    )?
    .trim_end()
    .to_owned();
    if let Some(earlier) = &context.earlier {
        delivered = format!(
            "{}\n\n{delivered}",
            earlier_part(context, earlier)?.trim_end()
        );
    }
    if let Some(recipient) = &context.recipient {
        delivered.push_str("\n\n");
        delivered.push_str(developer_message::recipient_part(recipient)?.trim_end());
    }
    let external = context.tools.iter().map(String::as_str).collect::<Vec<_>>();
    // Core knows and removes such a Session by the evaluator's template.
    let base = termloop_launch::LaunchRequest {
        observation,
        mcp: Some(mcp.connection()),
        approved_tools: &own_tools,
        approved_external_tools: &external,
        ..account_services_launch(
            agent_id,
            cwd,
            &playbook_evaluation::PLAYBOOK_EVALUATOR_TEMPLATE,
            selection,
            conversation,
        )?
    };
    let mut resolved = termloop_launch::resolve(base)?;
    resolved.positional_message(
        &delivered,
        format!("resources/prompts/{}.md", template.id),
        "Outside action",
    )?;
    resolved.add_binding("outsideActionTemplateRef", template.id);
    resolved.add_binding("outsideActionTemplateVersion", template.version.to_string());
    resolved.set_provenance_content(&delivered);
    Ok(resolved.into_payload())
}

fn begins_with_a_copy(conversation: &AgentConversationLaunch<'_>) -> bool {
    match conversation {
        AgentConversationLaunch::WithAccount { conversation, .. } => {
            begins_with_a_copy(conversation)
        }
        conversation => matches!(conversation, AgentConversationLaunch::Fork { .. }),
    }
}

fn earlier_part(
    context: &OutsideActionContext,
    earlier: &EarlierWork,
) -> Result<String, InvocationError> {
    let commit = earlier.commit.as_deref();
    if !commit.is_none_or(termloop_domain::valid_commit_oid) {
        return Err(InvocationError::InvalidPromptBinding);
    }
    assistant::validate_template_asset(&CONTINUED_ACTION_TEMPLATE)?;
    // One line of JSON, like the facts.
    let facts = serde_json::json!({
        "step": earlier.step,
        "answer": earlier.answer,
        "commit": commit,
        "changedSince": commit.map(|commit| commit != context.head_commit),
    })
    .to_string();
    bind_ordered(
        CONTINUED_ACTION_TEMPLATE.body(),
        &[("earlier", facts.as_str())],
    )
}

/// The same launch without anything it may call. Its first line of output
/// names every service and tool of the account; whoever reads it stops it
/// there.
pub fn outside_tool_reading(
    agent_id: &str,
    cwd: &str,
    account: Option<&termloop_agents::AgentAccountContext>,
) -> Result<LaunchPayload, InvocationError> {
    let template = &OUTSIDE_TOOL_READING_TEMPLATE;
    assistant::validate_template_asset(template)?;
    let selection = termloop_domain::AgentLaunchSelection {
        permission: "plan".into(),
        ..Default::default()
    };
    let mut resolved = termloop_launch::resolve(account_services_launch(
        agent_id,
        cwd,
        template,
        &selection,
        EVERY_FRESH_RUN.in_account(account),
    )?)?;
    resolved.positional_message(
        template.body().trim_end(),
        format!("resources/prompts/{}.md", template.id),
        "Outside tool reading",
    )?;
    Ok(resolved.into_payload())
}

fn account_services_launch<'a>(
    agent_id: &'a str,
    cwd: &'a str,
    template: &'a PromptTemplate,
    selection: &'a termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'a>,
) -> Result<termloop_launch::LaunchRequest<'a>, InvocationError> {
    if agent_id != "claude" {
        return Err(InvocationError::UnsupportedAgent(agent_id.to_owned()));
    }
    Ok(termloop_launch::LaunchRequest {
        model: &selection.model,
        permission: &selection.permission,
        reasoning: &selection.reasoning,
        conversation,
        claude_print: Some(termloop_launch::ClaudePrintPolicy {
            tools: &[TOOL_SEARCH],
            allowed_rules: &[TOOL_SEARCH],
            denied_rules: &[],
            may_resume: false,
            may_fork: true,
        }),
        claude_account_services: true,
        ..termloop_launch::LaunchRequest::interactive(agent_id, cwd, template)
    })
}
