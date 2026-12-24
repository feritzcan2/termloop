//! The launch of the Product Owner, who finds out what a person in a chat
//! thread asks for. It runs unattended, only reads files of one checkout, and
//! answers through its two tools. What people wrote reaches it as data.

use super::*;
use termloop_domain::RequestDefinition;

pub(super) const PRODUCT_OWNER_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.product-owner",
    version: 2,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.product-owner.md"),
};

pub(super) const PRODUCT_OWNER_FOLLOW_UP_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.product-owner-follow-up",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.product-owner-follow-up.md"
    ),
};

/// The only MCP tools it may call. Each ends its run.
pub const PRODUCT_OWNER_MCP_TOOLS: [&str; 2] = ["request_reply", "request_define"];

/// The messages of one prompt. It is one argument of the agent's process,
/// which Linux limits to 128 KiB.
pub const PRODUCT_OWNER_THREAD_MAX_BYTES: usize = 64 * 1_024;

/// No shell: files are read inside the checkout, and nothing else is there.
const CLAUDE_TOOLS: [&str; 3] = ["Read", "Grep", "Glob"];
const CLAUDE_DENIED: [&str; 9] = [
    "Bash",
    "Edit",
    "Write",
    "NotebookEdit",
    "WebFetch",
    "WebSearch",
    "Read(**/.env*)",
    "Read(**/*.pem)",
    "Read(**/*.key)",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductOwnerMessage {
    /// Untrusted, as is everything else in it.
    pub from: String,
    pub is_the_agents: bool,
    /// It stood in the thread before anyone asked the agent.
    pub before_the_request: bool,
    pub text: String,
    pub questions: Vec<String>,
    pub definition: Option<RequestDefinition>,
}

/// What the agent's checkout stands at, as TermLoop observed it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProductOwnerCheckout {
    pub commit: Option<String>,
    /// The tracked branch whose newest commit it is; else it may be behind.
    pub newest_of: Option<String>,
    /// Where it stood when a continued agent last read it.
    pub previous_commit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductOwnerContext {
    pub agent_name: String,
    pub agent_instructions: String,
    pub checkout: ProductOwnerCheckout,
    /// It sent a definition that nobody replaced or decided on yet.
    pub definition_stands: bool,
    /// The whole thread, or only what is new to a continued agent.
    pub messages: Vec<ProductOwnerMessage>,
}

/// `conversation` decides what the agent is told: a continued one only what
/// is new. It takes no provider whose agent has a shell of its own.
pub fn product_owner_headless(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    context: &ProductOwnerContext,
) -> Result<LaunchPayload, InvocationError> {
    if agent_id != "claude" {
        return Err(InvocationError::UnsupportedAgent(agent_id.to_owned()));
    }
    let continues = continues(&conversation);
    let messages = thread_lines(&context.messages)?;
    let checkout = checkout_line(&context.checkout, continues)?;
    let definition = serde_json::json!({ "openDefinition": context.definition_stands }).to_string();
    let (template, bindings) = if continues {
        (
            &PRODUCT_OWNER_FOLLOW_UP_TEMPLATE,
            vec![
                ("checkout", checkout),
                ("definition", definition),
                ("messages", messages),
            ],
        )
    } else {
        let name = context.agent_name.trim();
        let instructions = context.agent_instructions.trim();
        if name.is_empty()
            || name.chars().any(char::is_control)
            || instructions.is_empty()
            || instructions.len() > termloop_domain::TEAM_AGENT_INSTRUCTIONS_MAX_BYTES
        {
            return Err(InvocationError::InvalidPromptBinding);
        }
        (
            &PRODUCT_OWNER_TEMPLATE,
            vec![
                ("agent_name", name.to_owned()),
                ("checkout", checkout),
                ("agent_instructions", instructions.to_owned()),
                ("definition", definition),
                ("messages", messages),
            ],
        )
    };
    assistant::validate_template_asset(template)?;
    let ordered = bindings
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect::<Vec<_>>();
    let delivered = bind_ordered(template.body(), &ordered)?
        .trim_end()
        .to_owned();
    let mut resolved = playbook_evaluation::resolve_headless_manifest_with(
        termloop_launch::ClaudePrintPolicy {
            tools: &CLAUDE_TOOLS,
            allowed_rules: &[],
            denied_rules: &CLAUDE_DENIED,
            // A follow-up goes on with the request's conversation.
            may_resume: true,
        },
        agent_id,
        cwd,
        selection,
        conversation,
        observation,
        mcp,
        false,
        &PRODUCT_OWNER_MCP_TOOLS,
        None,
        &[],
    )?;
    resolved.positional_message(
        &delivered,
        format!("resources/prompts/{}.md", template.id),
        "Request from a thread",
    )?;
    resolved.set_bindings(
        bindings
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    );
    resolved.add_binding("requestTemplateRef", template.id);
    resolved.add_binding("requestTemplateVersion", template.version.to_string());
    resolved.set_provenance_content(&delivered);
    Ok(resolved.into_payload())
}

fn continues(conversation: &AgentConversationLaunch<'_>) -> bool {
    match conversation {
        AgentConversationLaunch::WithAccount { conversation, .. } => continues(conversation),
        AgentConversationLaunch::Resume { .. } => true,
        AgentConversationLaunch::Fresh { .. }
        | AgentConversationLaunch::Fork { .. }
        | AgentConversationLaunch::Attach { .. } => false,
    }
}

fn checkout_line(
    checkout: &ProductOwnerCheckout,
    continues: bool,
) -> Result<String, InvocationError> {
    let valid = |oid: &Option<String>| oid.as_deref().is_none_or(termloop_domain::valid_commit_oid);
    if !valid(&checkout.commit)
        || !valid(&checkout.previous_commit)
        || !checkout
            .newest_of
            .as_deref()
            .is_none_or(termloop_domain::valid_tracked_branch_name)
    {
        return Err(InvocationError::InvalidPromptBinding);
    }
    let mut line = serde_json::json!({
        "commit": checkout.commit,
        "branch": checkout.newest_of,
        "newest": checkout.newest_of.is_some(),
    });
    if continues {
        line["changed"] = serde_json::json!(
            checkout
                .commit
                .as_ref()
                .zip(checkout.previous_commit.as_ref())
                .map(|(now, before)| now != before)
        );
    }
    Ok(data_line(&line).replace('`', "'"))
}

/// One line that cannot hold the end of the block it stands in.
fn data_line(value: &serde_json::Value) -> String {
    value.to_string().replace('<', "\\u003c")
}

fn message_line(message: &ProductOwnerMessage) -> String {
    let mut line = serde_json::json!({
        "from": message.from,
        "role": if message.is_the_agents { "you" } else { "person" },
        "text": message.text,
    });
    if message.before_the_request {
        line["saidBeforeYouWereAsked"] = serde_json::json!(true);
    }
    if !message.questions.is_empty() {
        line["questions"] = serde_json::json!(message.questions);
    }
    if let Some(definition) = &message.definition {
        line["definition"] = serde_json::json!({
            "title": definition.title,
            "goal": definition.goal,
            "acceptanceCriteria": definition.acceptance_criteria,
            "outOfScope": definition.out_of_scope,
            "notes": definition.notes,
        });
    }
    data_line(&line)
}

/// The message that asked, and as many of the newest as fit, in their order.
fn thread_lines(messages: &[ProductOwnerMessage]) -> Result<String, InvocationError> {
    let asked = messages
        .iter()
        .position(|message| !message.before_the_request)
        .ok_or(InvocationError::InvalidPromptBinding)?;
    // Room for the line that says how many are missing.
    let mut left = PRODUCT_OWNER_THREAD_MAX_BYTES - 64;
    let mut lines = Vec::new();
    let newest = (0..messages.len()).rev().filter(|index| *index != asked);
    for index in std::iter::once(asked).chain(newest) {
        let line = message_line(&messages[index]);
        let Some(after) = left.checked_sub(line.len() + 1) else {
            break;
        };
        left = after;
        lines.push((index, line));
    }
    if lines.is_empty() {
        return Err(InvocationError::InvalidPromptBinding);
    }
    let omitted = messages.len() - lines.len();
    lines.sort_unstable_by_key(|(index, _)| *index);
    let mut lines = lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>();
    if omitted > 0 {
        lines.insert(
            0,
            serde_json::json!({ "omittedOlderMessages": omitted }).to_string(),
        );
    }
    Ok(lines.join("\n"))
}
