/// A product supplies its own visible template and authority. Provider argument
/// syntax and the private payload remain owned by the launch package.
pub struct LaunchRequest<'a> {
    pub agent_id: &'a str,
    pub cwd: &'a str,
    pub template: &'a PromptTemplate,
    pub model: &'a str,
    pub permission: &'a str,
    pub reasoning: &'a str,
    pub prompt: Option<&'a str>,
    pub conversation: AgentConversationLaunch<'a>,
    pub observation: Option<AgentObservationLaunch<'a>>,
    pub mcp: Option<McpConnection<'a>>,
    pub provider_instructions_source: Option<&'a PromptTemplate>,
    pub provider_instructions: Option<&'a str>,
    /// Visible instructions appended after the provider instructions for a
    /// launch into a managed Task worktree. Claude and Codex only.
    pub task_worktree_instructions: Option<&'a PromptTemplate>,
    pub attachments: &'a [ImageAttachment],
    pub codex_project_trust: CodexProjectTrust,
    pub executable_directory: Option<&'a Path>,
    pub explicit_configuration: bool,
    pub execution: Option<CodexExecutionPolicy>,
    /// Explicit policy for the provider workspace-write sandbox; None inherits its configuration.
    pub workspace_network: Option<bool>,
    pub approved_tools: &'a [&'a str],
    /// Tools of the agent's own MCP servers that run without asking, as
    /// `mcp__<server>__<tool>`; never the launch's own MCP server.
    pub approved_external_tools: &'a [&'a str],
    /// How long the agent waits for one answer of the launch's own MCP
    /// server, when its tools take longer than the provider's default.
    pub mcp_tool_timeout_seconds: Option<u32>,
    /// The working directory is someone's code the agent may read but never
    /// change: Claude loses its file-editing tools and Codex runs in the
    /// read-only sandbox, whatever the permission selection.
    pub read_only_workspace: bool,
    /// When the provider compacts its conversation; None keeps the provider's
    /// own configuration. Only Claude and Codex accept it.
    pub auto_compaction: Option<termloop_domain::AutoCompactionSettings>,
    /// Runs Claude once in print mode for a run nobody attends, replacing the
    /// permission selection with exactly this policy. Claude only, fresh or
    /// resumed, with the read-only `plan` selection.
    pub claude_print: Option<ClaudePrintPolicy<'a>>,
    /// Lets a Claude print-mode run also load the services connected to its
    /// own account, beside the launch's own MCP server. What it may call of
    /// them stays with `approved_external_tools`. Only with `claude_print`.
    pub claude_account_services: bool,
}

/// What a Claude print-mode run may do. Nothing else is available or
/// approved: a call no rule allows is denied without asking, and no settings
/// file or MCP configuration in the folder or the user's account can widen
/// it: the account's services load only with `claude_account_services`, and
/// even then only an approved tool of theirs runs. The launch's own MCP tools
/// are approved through `approved_tools`.
#[derive(Clone, Copy)]
pub struct ClaudePrintPolicy<'a> {
    /// The built-in tools the run has at all.
    pub tools: &'a [&'a str],
    /// Permission rules that run without asking.
    pub allowed_rules: &'a [&'a str],
    /// Permission rules that are always denied, even when an allowed rule
    /// matches.
    pub denied_rules: &'a [&'a str],
    /// Whether the run may continue an earlier conversation. Every limit is
    /// given anew then, as on a fresh run.
    pub may_resume: bool,
    /// Whether the run may begin with a copy of an earlier conversation, which
    /// stays as it is. Every limit is given anew here too.
    pub may_fork: bool,
}

impl<'a> LaunchRequest<'a> {
    pub fn interactive(agent_id: &'a str, cwd: &'a str, template: &'a PromptTemplate) -> Self {
        Self {
            agent_id,
            cwd,
            template,
            model: "default",
            permission: "default",
            reasoning: "default",
            prompt: None,
            conversation: AgentConversationLaunch::Fresh { resume_ref: None },
            observation: None,
            mcp: None,
            provider_instructions_source: None,
            provider_instructions: None,
            task_worktree_instructions: None,
            attachments: &[],
            codex_project_trust: CodexProjectTrust::Inherit,
            executable_directory: None,
            explicit_configuration: false,
            execution: None,
            workspace_network: None,
            approved_tools: &[],
            approved_external_tools: &[],
            mcp_tool_timeout_seconds: None,
            read_only_workspace: false,
            auto_compaction: None,
            claude_print: None,
            claude_account_services: false,
        }
    }
}

#[derive(Clone, Copy)]
pub struct McpConnection<'a> {
    pub endpoint: &'a str,
    pub token: &'a str,
    pub claude_config_path: &'a str,
    pub server_name: &'a str,
    pub instructions: Option<&'a PromptTemplate>,
}

/// Noninteractive execution is deliberately explicit; it never inherits the
/// interactive user's plugin, hook, or rules configuration.
#[derive(Clone, Copy)]
pub struct CodexExecutionPolicy {
    pub sandbox: CodexSandbox,
    pub network: bool,
    pub web_search: bool,
}

#[derive(Clone, Copy)]
pub enum CodexSandbox {
    ReadOnly,
    WorkspaceWrite,
}

/// Daemon-private provider identity; Debug and public manifests never reveal it.
#[derive(Clone)]
pub struct ConversationHandle(termloop_domain::ResumeRef);
impl ConversationHandle {
    pub fn from_native(provider: &str, identity: String) -> Result<Self, InvocationError> {
        let provider = match provider {
            "claude" => termloop_domain::ResumeProvider::Claude,
            "codex" => termloop_domain::ResumeProvider::Codex,
            "gemini" => termloop_domain::ResumeProvider::Gemini,
            "opencode" => termloop_domain::ResumeProvider::Opencode,
            _ => return Err(InvocationError::UnsupportedAgent(provider.into())),
        };
        termloop_domain::ResumeRef::for_provider(provider, identity)
            .map(Self)
            .ok_or(InvocationError::InvalidResumeReference)
    }
    pub fn resume(&self) -> AgentConversationLaunch<'_> {
        AgentConversationLaunch::Resume {
            resume_ref: &self.0,
        }
    }
    pub fn fork(&self) -> AgentConversationLaunch<'_> {
        AgentConversationLaunch::Fork {
            source_ref: &self.0,
        }
    }
}
impl std::fmt::Debug for ConversationHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ConversationHandle(<private>)")
    }
}

/// The same explicit product tool/network policy must reach the execution
/// server on both fresh and resumed remote TUI connections.
#[derive(Clone, Default)]
pub struct CodexRuntimePolicy {
    pub approved_tools: Vec<String>,
    pub approved_external_tools: Vec<String>,
    pub workspace_network: Option<bool>,
    /// Codex runs compaction in its App Server, so the threshold must reach it.
    pub post_turn_compact_threshold_percent: Option<u8>,
}
