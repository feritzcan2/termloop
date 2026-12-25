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
    version: 8,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-evaluator-task-context.md"
    ),
};

pub(super) const PLAYBOOK_EVALUATOR_HEADLESS_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-evaluator-headless",
    version: 7,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-evaluator-headless.md"
    ),
};

pub(super) const PLAYBOOK_EVALUATOR_NO_EXIT_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-evaluator-no-exit",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-evaluator-no-exit.md"
    ),
};

pub(super) const PLAYBOOK_EVALUATOR_CHANGE_COMPARISON_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-evaluator-change-comparison",
    version: 2,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-evaluator-change-comparison.md"
    ),
};

/// Two pull requests that may be one change. Every value is TermLoop's own
/// observation or Project configuration, never text of a pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybookChangeComparison<'a> {
    pub first_number: u64,
    pub first_head: &'a str,
    /// The commit before the change, when it could be determined.
    pub first_base: Option<&'a str>,
    pub second_number: u64,
    pub second_head: &'a str,
    pub second_base: Option<&'a str>,
    pub target_branch: &'a str,
}

/// The completion rule of a run that compares two pull requests, in place of
/// the step's own.
pub fn playbook_change_comparison_rule(
    comparison: &PlaybookChangeComparison<'_>,
) -> Result<String, InvocationError> {
    let commits = [
        Some(comparison.first_head),
        comparison.first_base,
        Some(comparison.second_head),
        comparison.second_base,
    ];
    if commits
        .into_iter()
        .flatten()
        .any(|oid| !termloop_domain::valid_commit_oid(oid))
        || comparison.target_branch.is_empty()
        || comparison.target_branch.chars().any(char::is_control)
    {
        return Err(InvocationError::InvalidPromptBinding);
    }
    let template = &PLAYBOOK_EVALUATOR_CHANGE_COMPARISON_TEMPLATE;
    assistant::validate_template_asset(template)?;
    Ok(bind_ordered(
        template.body(),
        &[
            ("target_branch", comparison.target_branch),
            ("first_number", &comparison.first_number.to_string()),
            ("first_head", comparison.first_head),
            ("first_base", comparison.first_base.unwrap_or("null")),
            ("second_number", &comparison.second_number.to_string()),
            ("second_head", comparison.second_head),
            ("second_base", comparison.second_base.unwrap_or("null")),
        ],
    )?
    .trim()
    .to_owned())
}

/// What an evaluator reads with a step whose no leads somewhere. Everywhere
/// else a block only says that the step could not be proven.
pub fn playbook_evaluator_no_exit_instructions() -> &'static str {
    PLAYBOOK_EVALUATOR_NO_EXIT_TEMPLATE.body().trim()
}

/// The evaluator's own TermLoop MCP tools, the only MCP tools an unattended
/// run may call. Both act only on this evaluator's own check.
pub const PLAYBOOK_EVALUATOR_HEADLESS_MCP_TOOLS: [&str; 2] =
    ["playbook_evaluation_read", "playbook_evaluation_complete"];

/// The same tools, and the one that runs a command in the run's container.
/// Only a run that has such a container gets it.
pub const PLAYBOOK_EVALUATOR_RUN_MCP_TOOLS: [&str; 3] = [
    PLAYBOOK_EVALUATOR_HEADLESS_MCP_TOOLS[0],
    PLAYBOOK_EVALUATOR_HEADLESS_MCP_TOOLS[1],
    "playbook_run_command",
];

/// How much longer than a command itself the agent waits for its answer.
const RUN_COMMAND_ANSWER_GRACE_SECONDS: u32 = 120;

/// The built-in Claude tools an unattended evaluator has at all. Editing,
/// web, notebook, and agent tools are not among them.
pub const PLAYBOOK_EVALUATOR_HEADLESS_CLAUDE_TOOLS: [&str; 4] = ["Read", "Grep", "Glob", "Bash"];

/// The only shell commands an unattended Claude evaluator runs without being
/// refused. File reads need no rule: print mode allows them inside the
/// working directory only, and a rule naming `Read` would open every path.
/// Each command reads: the repository's history and the pull request's
/// state. `sleep 5` is the evaluator prompt's wait for its MCP server.
pub const PLAYBOOK_EVALUATOR_HEADLESS_CLAUDE_ALLOWED: [&str; 12] = [
    "Bash(git log *)",
    "Bash(git show *)",
    "Bash(git diff *)",
    "Bash(git status)",
    "Bash(git status *)",
    "Bash(git rev-parse *)",
    "Bash(git merge-base *)",
    "Bash(gh pr view *)",
    "Bash(gh pr diff *)",
    "Bash(gh pr checks *)",
    "Bash(sleep 5)",
    "Bash(git ls-files *)",
];

/// Refused even where an allowed rule or print mode's own read-only command
/// list would match. `--output` (which Git also accepts abbreviated) writes a
/// file and `--no-index` reads files outside the repository; `--web` opens a
/// browser and `--watch` waits until the deadline; the environment commands
/// print the run's credentials. `gh` reads only the checkout's own pull
/// requests: the server's GitHub account may read private repositories, and
/// the evidence is published on a possibly public pull request. Every way to
/// name another repository (`-R`/`--repo`, a URL, `OWNER/REPO#N`, a
/// `HOST/OWNER/REPO`) contains a `/`, so any `gh` argument with one is
/// refused, a slashed branch name included; the number needs none. A leading
/// `GH_REPO=`/`GH_HOST=` (or any `GH_`/`GITHUB_` variable) selects a
/// repository, host, or token too, and is refused wherever it appears.
pub const PLAYBOOK_EVALUATOR_HEADLESS_CLAUDE_DENIED: [&str; 22] = [
    "Edit",
    "Write",
    "NotebookEdit",
    "WebFetch",
    "WebSearch",
    "Bash(git *--ou*)",
    "Bash(git *--no-index*)",
    "Bash(gh *--web*)",
    "Bash(gh * -w*)",
    "Bash(gh *--watch*)",
    "Bash(gh */*)",
    "Bash(gh *-R*)",
    "Bash(gh *--repo*)",
    "Bash(gh *://*)",
    "Bash(*GH_*)",
    "Bash(*GITHUB_*)",
    "Bash(env*)",
    "Bash(printenv*)",
    "Bash(export*)",
    "Bash(set*)",
    "Bash(echo *)",
    "Bash(printf *)",
];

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
    /// The commit the evaluator's own checkout stands at.
    pub checkout: PlaybookEvaluatorCheckout,
    /// What CI reported for that commit, the same for every provider.
    pub ci_results: PlaybookEvaluatorCiResults,
    /// What the pull request says about itself.
    pub pull_request: PlaybookPullRequest,
    /// Whether the run may use the server's own `gh` login. Never where the
    /// server reads the repository as its App or with a stored token: `gh`
    /// would fail there, or act as somebody else.
    pub github_cli: bool,
    /// What reviewers still ask for; only for a step that is kept watched.
    pub review_feedback: Option<PlaybookReviewFeedback>,
    /// The Team agent the step names, when it names one.
    pub team_agent: Option<PlaybookEvaluatorTeamAgent>,
    /// The container this run may run commands in, when it has one. Only the
    /// headless launch carries it.
    pub run_environment: Option<PlaybookEvaluatorRunEnvironment>,
    /// The Team agent may run commands, but the Project has no run environment
    /// turned on. It changes what the run is told, never what it may do. Only
    /// the headless launch carries it, and never together with a container.
    pub reading_only: bool,
    /// The repository's own rules. Only a headless launch carries them.
    pub repository_rules: RepositoryRules,
    /// What earlier runs of the step taught. Only a headless launch carries it.
    pub way: Option<ToldStepWay>,
}

/// The checkout prepared for one unattended evaluation. The commits are
/// TermLoop's own observations; the branch name is Project configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookEvaluatorCheckout {
    pub commit: String,
    /// The commit the change is compared with, when it could be determined.
    pub base_commit: Option<String>,
    pub reason: PlaybookEvaluatorCheckoutReason,
}

/// Why the checkout stands at its commit. The Task context asset explains
/// each wire name to the evaluator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybookEvaluatorCheckoutReason {
    PullRequestHead,
    LandedOnBranch { branch: String },
    TrackedBranchTip { branch: String },
    ComparedPullRequest,
}

impl PlaybookEvaluatorCheckoutReason {
    fn wire(&self) -> &'static str {
        match self {
            Self::PullRequestHead => "pullRequestHead",
            Self::LandedOnBranch { .. } => "landedOnBranch",
            Self::TrackedBranchTip { .. } => "trackedBranchTip",
            Self::ComparedPullRequest => "comparedPullRequest",
        }
    }

    fn branch(&self) -> Option<&str> {
        match self {
            Self::PullRequestHead | Self::ComparedPullRequest => None,
            Self::LandedOnBranch { branch } | Self::TrackedBranchTip { branch } => Some(branch),
        }
    }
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
    if context.run_environment.is_some()
        || context.reading_only
        || !outside_evidence::outside_tools(context).is_empty()
    {
        return Err(InvocationError::InvalidPromptBinding);
    }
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

/// The unattended evaluator of a Task without its own Agent, run once and
/// non-interactively: Claude in print mode, Codex through `codex exec`. It
/// gets the same instructions and Task context as
/// [`playbook_evaluator_with_task_context`], plus how such a run works. Only
/// the read-only `plan` selection runs this way; Claude may read the checkout,
/// run the read-only commands above, and call its two TermLoop tools, and
/// Codex runs in its read-only sandbox with those two tools approved. A run
/// with a container of its own also gets the tool that runs commands there.
/// Neither run asks anyone anything: whatever is not allowed is refused.
#[allow(clippy::too_many_arguments)]
pub fn playbook_evaluator_headless(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    managed_worktree: bool,
    context: &PlaybookEvaluatorTaskContext,
) -> Result<LaunchPayload, InvocationError> {
    if selection.permission != "plan" {
        return Err(InvocationError::UnsupportedPermission {
            agent_id: agent_id.to_owned(),
            permission: selection.permission.clone(),
        });
    }
    if context.reading_only && context.run_environment.is_some() {
        return Err(InvocationError::InvalidPromptBinding);
    }
    let (bindings, rendered) = bind_task_context(context)?;
    let template = &PLAYBOOK_EVALUATOR_TEMPLATE;
    let headless_template = &PLAYBOOK_EVALUATOR_HEADLESS_TEMPLATE;
    assistant::validate_template_asset(headless_template)?;
    let mut delivered = format!(
        "{}\n\n{rendered}\n\n{}",
        template.body().trim_end(),
        headless_template.body().trim()
    );
    let run_environment = context
        .run_environment
        .as_ref()
        .map(run_environment::bind_run_environment)
        .transpose()?;
    if let Some((_, section)) = &run_environment {
        delivered.push_str("\n\n");
        delivered.push_str(section.trim_start());
    }
    let outside = outside_evidence::outside_tools(context);
    let outside_section = outside_evidence::append_outside_tools(outside, &mut delivered)?;
    let reading_only_template = &run_environment::PLAYBOOK_EVALUATOR_READING_ONLY_TEMPLATE;
    if context.reading_only {
        assistant::validate_template_asset(reading_only_template)?;
        delivered.push_str("\n\n");
        delivered.push_str(reading_only_template.body().trim());
    }
    let way = step_helper::step_way_section(context.way.as_ref());
    if let Some((template, bindings)) = &way {
        assistant::validate_template_asset(template)?;
        let ordered = bindings
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect::<Vec<_>>();
        delivered.push_str("\n\n");
        delivered.push_str(bind_ordered(template.body(), &ordered)?.trim());
    }
    let rules =
        repository_rules::append_repository_rules(&context.repository_rules, &mut delivered)?;
    let mut resolved = resolve_headless_manifest(
        agent_id,
        cwd,
        selection,
        conversation,
        observation,
        mcp,
        managed_worktree,
        if run_environment.is_some() {
            &PLAYBOOK_EVALUATOR_RUN_MCP_TOOLS
        } else {
            &PLAYBOOK_EVALUATOR_HEADLESS_MCP_TOOLS
        },
        context
            .run_environment
            .as_ref()
            .map(|environment| command_answer_seconds(environment.command_timeout_seconds)),
        context.github_cli,
        outside,
    )?;
    let context_template = &PLAYBOOK_EVALUATOR_TASK_CONTEXT_TEMPLATE;
    let run_template = &run_environment::PLAYBOOK_EVALUATOR_RUN_ENVIRONMENT_TEMPLATE;
    let mut source = format!(
        "resources/prompts/{}.md + resources/prompts/{}.md + resources/prompts/{}.md",
        template.id, context_template.id, headless_template.id
    );
    if run_environment.is_some() {
        source.push_str(&format!(" + resources/prompts/{}.md", run_template.id));
    }
    if outside_section.is_some() {
        source.push_str(&format!(
            " + resources/prompts/{}.md",
            outside_evidence::PLAYBOOK_EVALUATOR_OUTSIDE_TOOLS_TEMPLATE.id
        ));
    }
    if context.reading_only {
        source.push_str(&format!(
            " + resources/prompts/{}.md",
            reading_only_template.id
        ));
    }
    if let Some((template, _)) = &way {
        source.push_str(&format!(" + resources/prompts/{}.md", template.id));
    }
    if let Some((template, _)) = &rules {
        source.push_str(&format!(" + resources/prompts/{}.md", template.id));
    }
    resolved.positional_message(&delivered, source, "Task Playbook evaluation")?;
    resolved.set_bindings(bindings);
    resolved.add_binding("contextTemplateRef", context_template.id);
    resolved.add_binding(
        "contextTemplateVersion",
        context_template.version.to_string(),
    );
    resolved.add_binding("runTemplateRef", headless_template.id);
    resolved.add_binding("runTemplateVersion", headless_template.version.to_string());
    if let Some((bindings, _)) = run_environment {
        for (name, value) in bindings {
            resolved.add_binding(name, value);
        }
        resolved.add_binding("runEnvironmentTemplateRef", run_template.id);
        resolved.add_binding(
            "runEnvironmentTemplateVersion",
            run_template.version.to_string(),
        );
    }
    for (name, value) in outside_section.into_iter().flatten() {
        resolved.add_binding(name, value);
    }
    if context.reading_only {
        resolved.add_binding("readingOnlyTemplateRef", reading_only_template.id);
        resolved.add_binding(
            "readingOnlyTemplateVersion",
            reading_only_template.version.to_string(),
        );
    }
    if let Some((template, bindings)) = way {
        resolved.add_binding("wayTemplateRef", template.id);
        resolved.add_binding("wayTemplateVersion", template.version.to_string());
        for (name, value) in bindings {
            resolved.add_binding(name, value);
        }
    }
    for (name, value) in rules.into_iter().flat_map(|(_, bindings)| bindings) {
        resolved.add_binding(name, value);
    }
    resolved.set_provenance_content(&delivered);
    Ok(resolved.into_payload())
}

/// How long a command may wait for the engine's memory before it starts.
pub const RUN_COMMAND_WAIT_SECONDS: u32 = 15 * 60;

/// How long an agent waits for one answer of a tool that runs commands.
pub(super) const fn command_answer_seconds(command_timeout_seconds: u32) -> u32 {
    command_timeout_seconds
        .saturating_add(RUN_COMMAND_WAIT_SECONDS)
        .saturating_add(RUN_COMMAND_ANSWER_GRACE_SECONDS)
}

/// The launch of an agent that runs once, read-only and unattended, and may
/// call exactly `approved_tools` of TermLoop's MCP server and `outside_tools`
/// of its account's services, which load only when it names some. It carries
/// the evaluator template as its provenance, by which Core knows such a
/// Session.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_headless_manifest(
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    managed_worktree: bool,
    approved_tools: &[&str],
    mcp_tool_timeout_seconds: Option<u32>,
    github_cli: bool,
    outside_tools: &[String],
) -> Result<ResolvedLaunchManifest, InvocationError> {
    let mut tools = PLAYBOOK_EVALUATOR_HEADLESS_CLAUDE_TOOLS.to_vec();
    let mut allowed_rules = PLAYBOOK_EVALUATOR_HEADLESS_CLAUDE_ALLOWED.to_vec();
    let mut denied_rules = PLAYBOOK_EVALUATOR_HEADLESS_CLAUDE_DENIED.to_vec();
    if !github_cli {
        allowed_rules.retain(|rule| !rule.starts_with("Bash(gh "));
        // Print mode's own list of read-only commands knows `gh` too.
        denied_rules.extend(["Bash(gh)", "Bash(gh *)"]);
    }
    if !outside_tools.is_empty() {
        tools.push(outside_action::TOOL_SEARCH);
        allowed_rules.push(outside_action::TOOL_SEARCH);
    }
    resolve_headless_manifest_with(
        termloop_launch::ClaudePrintPolicy {
            tools: &tools,
            allowed_rules: &allowed_rules,
            denied_rules: &denied_rules,
            may_resume: false,
            may_fork: false,
        },
        agent_id,
        cwd,
        selection,
        conversation,
        observation,
        mcp,
        managed_worktree,
        approved_tools,
        mcp_tool_timeout_seconds,
        outside_tools,
    )
}

/// The same with a Claude policy of the caller's own.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_headless_manifest_with(
    claude_policy: termloop_launch::ClaudePrintPolicy<'_>,
    agent_id: &str,
    cwd: &str,
    selection: &termloop_domain::AgentLaunchSelection,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
    managed_worktree: bool,
    approved_tools: &[&str],
    mcp_tool_timeout_seconds: Option<u32>,
    outside_tools: &[String],
) -> Result<ResolvedLaunchManifest, InvocationError> {
    let external = outside_tools.iter().map(String::as_str).collect::<Vec<_>>();
    if selection.permission != "plan" {
        return Err(InvocationError::UnsupportedPermission {
            agent_id: agent_id.to_owned(),
            permission: selection.permission.clone(),
        });
    }
    let codex_project_trust = if managed_worktree {
        CodexProjectTrust::ManagedWorkspace
    } else {
        CodexProjectTrust::Inherit
    };
    let base = termloop_launch::LaunchRequest {
        model: &selection.model,
        reasoning: &selection.reasoning,
        conversation,
        mcp: Some(mcp.connection()),
        task_worktree_instructions: (codex_project_trust == CodexProjectTrust::ManagedWorkspace)
            .then_some(&TASK_WORKTREE_AGENT_TEMPLATE),
        codex_project_trust,
        approved_tools,
        mcp_tool_timeout_seconds,
        ..termloop_launch::LaunchRequest::interactive(agent_id, cwd, &PLAYBOOK_EVALUATOR_TEMPLATE)
    };
    match agent_id {
        "claude" => termloop_launch::resolve(termloop_launch::LaunchRequest {
            permission: &selection.permission,
            observation,
            claude_print: Some(claude_policy),
            approved_external_tools: &external,
            claude_account_services: !external.is_empty(),
            ..base
        }),
        // `codex exec` ignores the user's configuration and rules, runs every
        // command in the read-only sandbox without network access, and never
        // asks for approval. It reports no hook or App Server status, so it
        // takes no observation transport.
        "codex" if external.is_empty() => {
            termloop_launch::resolve(termloop_launch::LaunchRequest {
                execution: Some(termloop_launch::CodexExecutionPolicy {
                    sandbox: termloop_launch::CodexSandbox::ReadOnly,
                    network: false,
                    web_search: false,
                }),
                ..base
            })
        }
        _ => Err(InvocationError::UnsupportedAgent(agent_id.to_owned())),
    }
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
    let bindings = task_context_bindings(context)?;
    let template = &PLAYBOOK_EVALUATOR_TASK_CONTEXT_TEMPLATE;
    assistant::validate_template_asset(template)?;
    let ordered = bindings
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect::<Vec<_>>();
    let mut rendered = bind_ordered(template.body(), &ordered)?
        .trim_end()
        .to_owned();
    let mut bindings = bindings
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
    pull_request::append_pull_request(
        &context.pull_request,
        context.github_cli,
        &mut bindings,
        &mut rendered,
    )?;
    review_feedback::append_review_feedback(
        context.review_feedback.as_ref(),
        &mut bindings,
        &mut rendered,
    )?;
    team_agent::append_team_agent(
        &team_agent::PLAYBOOK_EVALUATOR_TEAM_AGENT_TEMPLATE,
        context.team_agent.as_ref(),
        &mut bindings,
        &mut rendered,
    )?;
    Ok((bindings, rendered))
}

/// The values of the Task context, in the order its asset names them.
pub(super) fn task_context_bindings(
    context: &PlaybookEvaluatorTaskContext,
) -> Result<Vec<(&'static str, String)>, InvocationError> {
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
        || !termloop_domain::valid_commit_oid(&context.checkout.commit)
        || !context
            .checkout
            .base_commit
            .as_deref()
            .is_none_or(termloop_domain::valid_commit_oid)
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
    Ok([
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
            "pull_request_number",
            pull_request_number(context.pull_request_reference.as_deref())
                .map_or_else(|| "null".to_owned(), |number| number.to_string()),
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
        (
            "checkout_commit",
            untrusted(
                Some(&context.checkout.commit),
                PLAYBOOK_EVALUATOR_TASK_VALUE_MAX_BYTES,
            ),
        ),
        (
            "checkout_reason",
            format!("`{}`", context.checkout.reason.wire()),
        ),
        (
            "checkout_branch",
            untrusted(
                context.checkout.reason.branch(),
                PLAYBOOK_EVALUATOR_TASK_VALUE_MAX_BYTES,
            ),
        ),
        (
            "checkout_base_commit",
            untrusted(
                context.checkout.base_commit.as_deref(),
                PLAYBOOK_EVALUATOR_TASK_VALUE_MAX_BYTES,
            ),
        ),
    ]
    .into_iter()
    .chain(ci_results::ci_bindings(&context.ci_results))
    .collect())
}

/// The number of an `OWNER/REPO#N` pull request reference: the one form of
/// it a headless evaluator's `gh` accepts, since every other form names a
/// repository and is refused.
fn pull_request_number(reference: Option<&str>) -> Option<u64> {
    let (_, number) = reference?.trim().rsplit_once('#')?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    number.parse().ok().filter(|number| *number > 0)
}

/// `value` cut to at most `max_bytes` on a character boundary.
pub(super) fn bounded(value: &str, max_bytes: usize) -> &str {
    if value.len() <= max_bytes {
        return value;
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}
