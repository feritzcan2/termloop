fn validate_config_name(name: &str) -> Result<(), InvocationError> {
    if name.is_empty()
        || name.len() > 128
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(InvocationError::InvalidMcpEndpoint);
    }
    Ok(())
}

/// Splits `mcp__<server>__<tool>` of the agent's own MCP servers; the
/// launch's own server is approved by tool name instead. Callers that
/// accept such names validate them here, so they launch as accepted.
pub fn external_tool<'a>(
    name: &'a str,
    own_server: &str,
) -> Result<(&'a str, &'a str), InvocationError> {
    let mut parts = name
        .strip_prefix("mcp__")
        .ok_or(InvocationError::InvalidMcpEndpoint)?
        .split("__");
    let (Some(server), Some(tool), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(InvocationError::InvalidMcpEndpoint);
    };
    validate_config_name(server)?;
    validate_config_name(tool)?;
    if server == own_server {
        return Err(InvocationError::InvalidMcpEndpoint);
    }
    Ok((server, tool))
}

/// The `(server, tool)` pairs a launch approves: `tools` of its own server
/// and `external_tools` of the agent's other servers, each validated.
fn tool_approval_pairs<'a>(
    server: &'a str,
    tools: &[&'a str],
    external_tools: &[&'a str],
) -> Result<Vec<(&'a str, &'a str)>, InvocationError> {
    validate_config_name(server)?;
    for tool in tools {
        validate_config_name(tool)?;
    }
    let mut approvals: Vec<(&str, &str)> = tools.iter().map(|tool| (server, *tool)).collect();
    for name in external_tools {
        approvals.push(external_tool(name, server)?);
    }
    Ok(approvals)
}

/// Claude once in print mode, with nobody to answer a prompt. `dontAsk`
/// denies whatever no rule allows instead of asking, and `--permission-prompts
/// none` refuses any prompt that would still reach the host. `--restricted`
/// ignores the user, project, and local settings files, so neither the
/// user's own allow rules nor a `.claude/settings.json` in a checked-out pull
/// request can widen the policy or add hooks; the launch's `--settings`
/// still applies. `--strict-mcp-config` loads only the launch's own MCP
/// server, never one from the folder's `.mcp.json` or the user's account.
/// A run that is to use its account's services cannot have that flag, and
/// print mode starts the servers of a folder's `.mcp.json` without asking: a
/// pull request could name a program to start on this host. `--restricted`
/// loads none of them, nor the user's own local servers; `--setting-sources`
/// with nothing after it alone does the same, and stands beside it so that
/// this never rests on one flag.
/// The run streams its messages as JSON lines so its terminal shows the
/// work as it happens rather than only the final answer.
fn apply_claude_print_policy(
    arguments: &mut Vec<ResolvedArgument>,
    policy: ClaudePrintPolicy<'_>,
    server: Option<&str>,
    tools: &[&str],
    external_tools: &[&str],
    account_services: bool,
) -> Result<(), InvocationError> {
    let approvals = match server {
        Some(server) => tool_approval_pairs(server, tools, external_tools)?,
        None if tools.is_empty() && external_tools.is_empty() => Vec::new(),
        None => return Err(InvocationError::InvalidMcpEndpoint),
    };
    let rule_is_valid = |rule: &&str| {
        !rule.trim().is_empty()
            && rule.len() <= 256
            && !rule.contains(',')
            && !rule.chars().any(char::is_control)
    };
    if policy.tools.is_empty()
        || !policy.tools.iter().all(|tool| {
            !tool.is_empty() && tool.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
        || !policy.allowed_rules.iter().all(rule_is_valid)
        || !policy.denied_rules.iter().all(rule_is_valid)
    {
        return Err(InvocationError::InvalidPromptBinding);
    }
    let allowed = policy
        .allowed_rules
        .iter()
        .map(|rule| (*rule).to_owned())
        .chain(
            approvals
                .iter()
                .map(|(server, tool)| format!("mcp__{server}__{tool}")),
        )
        .collect::<Vec<_>>();
    for argument in [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--restricted",
        if account_services {
            "--setting-sources="
        } else {
            "--strict-mcp-config"
        },
        "--permission-mode",
        "dontAsk",
        "--permission-prompts",
        "none",
        "--tools",
    ] {
        arguments.push(ResolvedArgument::exact(argument, "unattended print-mode policy"));
    }
    arguments.push(ResolvedArgument::exact(
        policy.tools.join(","),
        "unattended print-mode policy",
    ));
    if !allowed.is_empty() {
        arguments.extend([
            ResolvedArgument::exact("--allowedTools", "unattended print-mode policy"),
            ResolvedArgument::exact(allowed.join(","), "unattended print-mode policy"),
        ]);
    }
    if !policy.denied_rules.is_empty() {
        arguments.extend([
            ResolvedArgument::exact("--disallowedTools", "unattended print-mode policy"),
            ResolvedArgument::exact(
                policy.denied_rules.join(","),
                "unattended print-mode policy",
            ),
        ]);
    }
    Ok(())
}

fn apply_tool_approvals(
    agent_id: &str,
    arguments: &mut Vec<ResolvedArgument>,
    server: &str,
    tools: &[&str],
    external_tools: &[&str],
) -> Result<(), InvocationError> {
    let approvals = tool_approval_pairs(server, tools, external_tools)?;
    if approvals.is_empty() {
        return Ok(());
    }
    if agent_id == "claude" {
        arguments.extend([
            ResolvedArgument::exact("--allowedTools", "authorized local application tools"),
            ResolvedArgument::exact(
                approvals
                    .iter()
                    .map(|(server, tool)| format!("mcp__{server}__{tool}"))
                    .collect::<Vec<_>>()
                    .join(","),
                "authorized local application tools",
            ),
        ]);
        return Ok(());
    }
    if agent_id != "codex" {
        return Err(InvocationError::UnsupportedAgent(agent_id.into()));
    }
    for (server, tool) in approvals {
        arguments.extend([
            ResolvedArgument::exact("-c", "authorized local automation tool"),
            ResolvedArgument::exact(
                format!("mcp_servers.{server}.tools.{tool}.approval_mode=\"approve\""),
                "authorized local automation tool",
            ),
        ]);
    }
    Ok(())
}

fn apply_execution_policy(
    agent_id: &str,
    arguments: &mut Vec<ResolvedArgument>,
    policy: CodexExecutionPolicy,
) -> Result<(), InvocationError> {
    if agent_id != "codex" {
        return Err(InvocationError::UnsupportedAgent(agent_id.into()));
    }
    arguments.insert(
        0,
        ResolvedArgument::exact("exec", "bounded automation execution"),
    );
    let sandbox = match policy.sandbox {
        CodexSandbox::ReadOnly => "read-only",
        CodexSandbox::WorkspaceWrite => "workspace-write",
    };
    for arg in [
        "--skip-git-repo-check",
        "--ignore-user-config",
        "--ignore-rules",
        "--sandbox",
        sandbox,
        "-c",
        "approval_policy=\"never\"",
    ] {
        arguments.push(ResolvedArgument::exact(arg, "automation execution policy"));
    }
    if policy.network {
        if !matches!(policy.sandbox, CodexSandbox::WorkspaceWrite) {
            return Err(InvocationError::InvalidPromptBinding);
        }
        arguments.extend([
            ResolvedArgument::exact("-c", "automation execution policy"),
            ResolvedArgument::exact(
                "sandbox_workspace_write.network_access=true",
                "automation execution policy",
            ),
        ]);
    }
    if policy.web_search {
        arguments.extend([
            ResolvedArgument::exact("-c", "automation execution policy"),
            ResolvedArgument::exact("web_search=\"live\"", "automation execution policy"),
        ]);
    }
    for feature in ["multi_agent", "plugins", "hooks", "apps"] {
        arguments.extend([
            ResolvedArgument::exact("--disable", "automation execution policy"),
            ResolvedArgument::exact(feature, "automation execution policy"),
        ]);
    }
    Ok(())
}

impl ResolvedLaunchManifest {
    pub fn inspectable_manifest(&self) -> &InspectableLaunchManifest {
        &self.inspectable
    }
    pub fn delivered_prompt(&self) -> Option<&str> {
        self.delivered_prompt.as_deref()
    }

    pub fn set_bindings(&mut self, bindings: Vec<(String, String)>) {
        self.bindings = bindings;
    }
    pub fn add_binding(&mut self, name: impl Into<String>, value: impl Into<String>) {
        self.bindings.push((name.into(), value.into()));
    }
    /// Records the product's composed source without exposing mutable argv or
    /// allowing the public manifest to diverge from the launch transport.
    pub fn set_provenance_content(&mut self, content: &str) {
        self.inspectable.provenance.delivered_digest = content_digest(content);
        finalize_digest(&mut self.inspectable);
    }

    pub fn set_first_message_source(&mut self, source: &str) {
        for part in &mut self.inspectable.content_parts {
            if part.kind == "firstMessage" {
                part.source = source.into();
            }
        }
        finalize_digest(&mut self.inspectable);
    }

    pub fn positional_message(
        &mut self,
        content: &str,
        source: impl Into<String>,
        purpose: &'static str,
    ) -> Result<(), InvocationError> {
        if self.delivered_prompt.is_some()
            || self.initial_input.is_some()
            || content.is_empty()
            || content.contains('\0')
        {
            return Err(InvocationError::InvalidPromptBinding);
        }
        // `cmd.exe` ends its command line at the first line break, so a `.cmd`
        // shim (npm-installed agent CLIs on Windows) would receive only the
        // first line. Such messages become the submitted first terminal turn.
        if self.target.kind() == termloop_platform::LaunchTargetKind::WindowsCmdScript
            && content.contains(['\n', '\r'])
        {
            let input = InitialInputDelivery::submitted(content)?;
            self.inspectable.content_parts.push(content_part(
                "first-message",
                "firstMessage",
                source,
                "terminalInput",
                content,
            ));
            self.inspectable.transport = transport("terminalInput", &input.delivered);
            self.initial_input = Some(input);
            self.delivered_prompt = Some(content.into());
            self.inspectable.provenance.delivered_digest = content_digest(content);
            finalize_digest(&mut self.inspectable);
            return Ok(());
        }
        self.arguments.extend([
            ResolvedArgument::exact("--", "first-message delimiter"),
            ResolvedArgument::private(content, purpose),
        ]);
        self.delivered_prompt = Some(content.into());
        self.inspectable.content_parts.push(content_part(
            "first-message",
            "firstMessage",
            source,
            "argv",
            content,
        ));
        self.inspectable.transport = transport("argv", content);
        self.inspectable.arguments = self
            .arguments
            .iter()
            .enumerate()
            .map(|(index, arg)| arg.inspect(index))
            .collect();
        self.inspectable.provenance.delivered_digest = content_digest(content);
        finalize_digest(&mut self.inspectable);
        Ok(())
    }
}
