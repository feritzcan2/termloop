//! The launch of an agent that fixes what a Playbook step's judge blocked. It
//! runs exactly as unattended and read-only on the server as that judge; the
//! change is made in its container and committed by TermLoop.

use super::*;
use serde::Serialize;

pub(super) const PLAYBOOK_FIXER_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-fixer",
    version: 7,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.playbook-fixer.md"),
};

pub(super) const PLAYBOOK_FIXER_TEAM_AGENT_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-fixer-team-agent",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-fixer-team-agent.md"
    ),
};

/// Added only for a step whose fixer has a Job of its own.
pub(super) const PLAYBOOK_FIXER_JOB_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-fixer-job",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.playbook-fixer-job.md"),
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
    /// The step's own Job for its fixer: Project configuration.
    pub job: Option<termloop_domain::PlaybookStepFixerJob>,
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
const VALUES: [&str; 33] = [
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
    let team_agent = context
        .task
        .team_agent
        .as_ref()
        .filter(|_| may_be_listed(&context.protected_paths))
        .ok_or(InvocationError::InvalidPromptBinding)?;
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
    unattended_change_launch(
        agent_id,
        cwd,
        selection,
        conversation,
        observation,
        mcp,
        ChangePrompt {
            template: &PLAYBOOK_FIXER_TEMPLATE,
            team_agent_template: &PLAYBOOK_FIXER_TEAM_AGENT_TEMPLATE,
            names: &VALUES,
            values,
            pull_request: Some(&context.task.pull_request),
            github_cli: context.task.github_cli,
            review_feedback: context.task.review_feedback.as_ref(),
            team_agent,
            job: context.job.as_ref(),
            sections: run_environment::unbuilt_section(environment)
                .into_iter()
                .collect(),
            repository_rules: &context.task.repository_rules,
            command_timeout_seconds: environment.command_timeout_seconds,
            label: "Task Playbook fix",
        },
    )
}

/// Whether the prompt can list these patterns, one per line of a block.
pub(super) fn may_be_listed(protected_paths: &[String]) -> bool {
    !protected_paths
        .iter()
        .any(|pattern| pattern.contains(char::is_control) || pattern.contains("```"))
}

/// What the agents that change code are told: an asset with its values, and
/// the Team agent they run as.
pub(super) struct ChangePrompt<'a> {
    pub(super) template: &'a PromptTemplate,
    pub(super) team_agent_template: &'a PromptTemplate,
    /// The asset's values, in the order it uses them.
    pub(super) names: &'a [&'static str],
    pub(super) values: Vec<(&'static str, String)>,
    /// `None` for work that has no pull request yet.
    pub(super) pull_request: Option<&'a PlaybookPullRequest>,
    pub(super) github_cli: bool,
    pub(super) review_feedback: Option<&'a PlaybookReviewFeedback>,
    pub(super) team_agent: &'a PlaybookEvaluatorTeamAgent,
    pub(super) job: Option<&'a termloop_domain::PlaybookStepFixerJob>,
    /// What only this launch says, in this order; only the rules follow it.
    pub(super) sections: Vec<(&'static PromptTemplate, Vec<(&'static str, String)>)>,
    pub(super) repository_rules: &'a RepositoryRules,
    pub(super) command_timeout_seconds: u32,
    pub(super) label: &'static str,
}

/// Launches such an agent: once, unattended, with its two tools only.
pub(super) fn unattended_change_launch(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    prompt: ChangePrompt<'_>,
) -> Result<LaunchPayload, InvocationError> {
    let ordered = prompt
        .names
        .iter()
        .map(|name| {
            prompt
                .values
                .iter()
                .find(|(known, _)| known == name)
                .map(|(name, value)| (*name, value.as_str()))
                .ok_or(InvocationError::InvalidPromptBinding)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let template = prompt.template;
    assistant::validate_template_asset(template)?;
    let mut delivered = bind_ordered(template.body(), &ordered)?
        .trim_end()
        .to_owned();
    let mut bindings = ordered
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect::<Vec<_>>();
    if let Some(pull_request) = prompt.pull_request {
        pull_request::append_pull_request(
            pull_request,
            prompt.github_cli,
            &mut bindings,
            &mut delivered,
        )?;
    }
    review_feedback::append_review_feedback(prompt.review_feedback, &mut bindings, &mut delivered)?;
    team_agent::append_team_agent(
        prompt.team_agent_template,
        Some(prompt.team_agent),
        &mut bindings,
        &mut delivered,
    )?;
    let mut source = format!(
        "resources/prompts/{}.md + resources/prompts/{}.md",
        template.id, prompt.team_agent_template.id
    );
    if let Some(job) = prompt.job {
        let template = &PLAYBOOK_FIXER_JOB_TEMPLATE;
        assistant::validate_template_asset(template)?;
        // The name is quoted, so it cannot pass for a line of the prompt.
        let name = serde_json::to_string(&job.name).expect("strings serialize");
        let values = [
            ("job_name", name.as_str()),
            ("job_instructions", job.instructions.as_str()),
        ];
        delivered.push_str("\n\n");
        delivered.push_str(bind_ordered(template.body(), &values)?.trim());
        bindings.extend(values.map(|(name, value)| (name.to_owned(), value.to_owned())));
        source.push_str(&format!(" + resources/prompts/{}.md", template.id));
    }
    for (template, values) in prompt.sections {
        assistant::validate_template_asset(template)?;
        let borrowed = values
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect::<Vec<_>>();
        delivered.push_str("\n\n");
        delivered.push_str(bind_ordered(template.body(), &borrowed)?.trim());
        bindings.extend(
            values
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value)),
        );
        source.push_str(&format!(" + resources/prompts/{}.md", template.id));
    }
    if let Some((template, values)) =
        repository_rules::append_repository_rules(prompt.repository_rules, &mut delivered)?
    {
        bindings.extend(
            values
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value)),
        );
        source.push_str(&format!(" + resources/prompts/{}.md", template.id));
    }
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
            playbook_evaluation::command_answer_seconds(prompt.command_timeout_seconds)
                .max(SUBMISSION_ANSWER_SECONDS),
        ),
        prompt.github_cli,
        // Whoever changes code reaches nothing outside.
        &[],
    )?;
    resolved.positional_message(&delivered, source, prompt.label)?;
    resolved.set_bindings(bindings);
    resolved.add_binding("fixerTemplateRef", template.id);
    resolved.add_binding("fixerTemplateVersion", template.version.to_string());
    resolved.set_provenance_content(&delivered);
    Ok(resolved.into_payload())
}

/// A submission lists, reads, commits, and pushes before it answers.
const SUBMISSION_ANSWER_SECONDS: u32 = 15 * 60;
