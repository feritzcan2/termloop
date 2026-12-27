#[derive(Clone, Copy)]
pub struct AgentMcpLaunch<'a> {
    pub endpoint: &'a str,
    pub token: &'a str,
    pub claude_config_path: &'a str,
    pub profile: AgentMcpProfile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentMcpProfile {
    Interactive,
    Improver,
    Steward,
    Helper,
    PlaybookEvaluator,
}

impl AgentMcpProfile {
    fn includes_interactive_instructions(self) -> bool {
        matches!(self, Self::Interactive | Self::Improver)
    }

    /// Tools that run without asking the user. Retitling only changes how the
    /// Agent's own Session is labelled, and a permission dialog for it would
    /// stop the turn. Every tool that reaches further keeps asking.
    fn approved_tools(self) -> &'static [&'static str] {
        match self {
            Self::Interactive => &["set_session_title"],
            _ => &[],
        }
    }
}

impl<'a> AgentMcpLaunch<'a> {
    pub fn connection(self) -> termloop_launch::McpConnection<'a> {
        termloop_launch::McpConnection {
            endpoint: self.endpoint,
            token: self.token,
            claude_config_path: self.claude_config_path,
            server_name: "termloop_next",
            instructions: self.profile.includes_interactive_instructions().then_some(&INTERACTIVE_AGENT_TEMPLATE),
        }
    }
}
