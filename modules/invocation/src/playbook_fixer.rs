//! The launch of an agent that fixes what a Playbook step's judge blocked. It
//! runs exactly as unattended and read-only on the server as that judge; the
//! change is made in its container and committed by TermLoop.

use super::*;
use serde::Serialize;

pub(super) const PLAYBOOK_FIXER_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-fixer",
    version: 2,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.playbook-fixer.md"),
};

pub(super) const PLAYBOOK_FIXER_TEAM_AGENT_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-fixer-team-agent",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-fixer-team-agent.md"
    ),
};

/// The only MCP tools a fixer may call. Neither reads or answers a step.
pub const PLAYBOOK_FIXER_MCP_TOOLS: [&str; 2] = ["playbook_run_command", "playbook_change_submit"];

const FINDING_VALUE_MAX_BYTES: usize = 1_024;

/// What the judge reported. All of it is untrusted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaybookFixerFinding {
    pub evidence: String,
    /// The conditions it did not find met, each with its evidence.
    pub open_criteria: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookFixerContext {
    /// As the judge got it, with the fixer's own agent and container.
    pub task: PlaybookEvaluatorTaskContext,
    pub finding: PlaybookFixerFinding,
    /// Project configuration.
    pub protected_paths: Vec<String>,
    pub files_max: usize,
    pub file_max_bytes: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FindingLine<'a> {
    evidence: &'a str,
    open_criteria: Vec<CriterionLine<'a>>,
}

#[derive(Serialize)]
struct CriterionLine<'a> {
    criterion: &'a str,
    evidence: &'a str,
}

/// The names of the asset's values, in the order it uses them.
const VALUES: [&str; 29] = [
    "milestone_title",
    "complete_when",
    "checkout_commit",
    "finding",
    "task_title",
    "task_brief",
    "pull_request_reference",
    "pull_request_number",
    "branch",
    "checkout_base_commit",
    "ci_results",
    "ci_counts",
    "ci_listed",
    "ci_all_read",
    "ci_checks",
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
pub fn playbook_fixer_headless(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    context: &PlaybookFixerContext,
) -> Result<LaunchPayload, InvocationError> {
    let environment = context
        .task
        .run_environment
        .as_ref()
        .ok_or(InvocationError::InvalidPromptBinding)?;
    if context.task.team_agent.is_none()
        || context
            .protected_paths
            .iter()
            .any(|pattern| pattern.contains(char::is_control) || pattern.contains("```"))
    {
        return Err(InvocationError::InvalidPromptBinding);
    }
    let shown = |value| playbook_evaluation::bounded(value, FINDING_VALUE_MAX_BYTES);
    let finding = serde_json::to_string(&FindingLine {
        evidence: shown(&context.finding.evidence),
        open_criteria: context
            .finding
            .open_criteria
            .iter()
            .take(termloop_domain::PLAYBOOK_CRITERIA_MAX)
            .map(|(criterion, evidence)| CriterionLine {
                criterion: shown(criterion),
                evidence: shown(evidence),
            })
            .collect(),
    })
    .expect("strings serialize");
    let (run, _) = run_environment::bind_run_environment(environment)?;
    let values = playbook_evaluation::task_context_bindings(&context.task)?
        .into_iter()
        .chain(run)
        .chain([
            ("finding", finding),
            ("protected_paths", context.protected_paths.join("\n")),
            ("files_max", context.files_max.to_string()),
            ("file_kb", (context.file_max_bytes / 1_024).to_string()),
        ])
        .collect::<Vec<_>>();
    let bindings = VALUES
        .iter()
        .map(|name| {
            values
                .iter()
                .find(|(known, _)| known == name)
                .cloned()
                .ok_or(InvocationError::InvalidPromptBinding)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let template = &PLAYBOOK_FIXER_TEMPLATE;
    assistant::validate_template_asset(template)?;
    let ordered = bindings
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect::<Vec<_>>();
    let mut delivered = bind_ordered(template.body(), &ordered)?
        .trim_end()
        .to_owned();
    let mut bindings = bindings
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect::<Vec<_>>();
    team_agent::append_team_agent(
        &PLAYBOOK_FIXER_TEAM_AGENT_TEMPLATE,
        context.task.team_agent.as_ref(),
        &mut bindings,
        &mut delivered,
    )?;
    let mut resolved = playbook_evaluation::resolve_headless_manifest(
        agent_id,
        cwd,
        selection,
        conversation,
        observation,
        mcp,
        false,
        &PLAYBOOK_FIXER_MCP_TOOLS,
        Some(
            playbook_evaluation::command_answer_seconds(environment.command_timeout_seconds)
                .max(SUBMISSION_ANSWER_SECONDS),
        ),
    )?;
    resolved.positional_message(
        &delivered,
        format!(
            "resources/prompts/{}.md + resources/prompts/{}.md",
            template.id, PLAYBOOK_FIXER_TEAM_AGENT_TEMPLATE.id
        ),
        "Task Playbook fix",
    )?;
    resolved.set_bindings(bindings);
    resolved.add_binding("fixerTemplateRef", template.id);
    resolved.add_binding("fixerTemplateVersion", template.version.to_string());
    resolved.set_provenance_content(&delivered);
    Ok(resolved.into_payload())
}

/// A submission lists, reads, commits, and pushes before it answers.
const SUBMISSION_ANSWER_SECONDS: u32 = 15 * 60;
