pub fn resolve(request: LaunchRequest<'_>) -> Result<ResolvedLaunchManifest, InvocationError> {
    let LaunchRequest {
        agent_id,
        cwd,
        template,
        model,
        permission,
        reasoning,
        prompt,
        conversation,
        observation,
        mcp,
        provider_instructions_source,
        provider_instructions: explicit_provider_instructions,
        task_worktree_instructions,
        attachments,
        codex_project_trust,
        executable_directory,
        explicit_configuration,
        execution,
        workspace_network,
        approved_tools,
        approved_external_tools,
        mcp_tool_timeout_seconds,
        read_only_workspace,
        auto_compaction,
        claude_print,
        claude_account_services,
    } = request;
    if let Some(settings) = auto_compaction
        && (!settings.is_valid() || !matches!(agent_id, "claude" | "codex"))
    {
        return Err(InvocationError::InvalidAutoCompaction);
    }
    let codex_compact_threshold = auto_compaction
        .filter(|_| agent_id == "codex")
        .map(|settings| settings.codex_threshold_percent);
    if let Some(instructions) = explicit_provider_instructions
        && (instructions.trim().is_empty() || instructions.len() > 64 * 1024)
    {
        return Err(InvocationError::InvalidDeveloperInstructions);
    }
    let (account, conversation) = match conversation {
        AgentConversationLaunch::WithAccount {
            account,
            conversation,
        } if account.agent_id == agent_id => (Some(account), *conversation),
        AgentConversationLaunch::WithAccount { .. } => {
            return Err(InvocationError::InvalidResumeReference);
        }
        conversation => (None, conversation),
    };
    // Checked on the conversation itself, so a run in a selected account
    // qualifies as well.
    if execution.is_some()
        && (permission != "default"
            || !matches!(
                conversation,
                AgentConversationLaunch::Fresh { resume_ref: None }
            )
            || observation.is_some())
    {
        return Err(InvocationError::InvalidPromptBinding);
    }
    // A fresh print run may carry the Session id Core assigned it
    // (`--session-id`). It resumes a conversation only where its policy says
    // so, and the same for a copy of one.
    if let Some(print) = claude_print
        && (agent_id != "claude"
            || permission != "plan"
            || read_only_workspace
            || execution.is_some()
            || !match conversation {
                AgentConversationLaunch::Fresh { .. } => true,
                AgentConversationLaunch::Resume { .. } => print.may_resume,
                AgentConversationLaunch::Fork { .. } => print.may_fork,
                _ => false,
            })
    {
        return Err(InvocationError::InvalidPromptBinding);
    }
    if claude_account_services && claude_print.is_none() {
        return Err(InvocationError::InvalidPromptBinding);
    }
    // `claude attach` takes only the conversation. The background process keeps
    // the configuration it started with, so nothing else may be requested here.
    if matches!(conversation, AgentConversationLaunch::Attach { .. })
        && (explicit_configuration
            || [model, permission, reasoning] != ["default"; 3]
            || observation.is_some()
            || mcp.is_some()
            || prompt.is_some()
            || explicit_provider_instructions.is_some()
            || task_worktree_instructions.is_some()
            || read_only_workspace)
    {
        return Err(InvocationError::InvalidResumeReference);
    }
    if template.id.trim().is_empty() {
        return Err(InvocationError::UnprovenancedPrompt);
    }
    if termloop_agents::executable_for(agent_id).is_none() {
        return Err(InvocationError::UnsupportedAgent(agent_id.to_owned()));
    }
    if observation.as_ref().is_some_and(|observation| {
        !observation_transport_matches_agent(agent_id, observation.transport)
    }) {
        return Err(InvocationError::InvalidObservationTransport);
    }
    let conversation_kind = match conversation {
        AgentConversationLaunch::Fresh { .. } | AgentConversationLaunch::Fork { .. } => "fresh",
        AgentConversationLaunch::Resume { .. } | AgentConversationLaunch::Attach { .. } => "resume",
        AgentConversationLaunch::WithAccount { .. } => {
            return Err(InvocationError::InvalidResumeReference);
        }
    };
    let inherits_codex_permissions = agent_id == "codex"
        && matches!(
            conversation,
            AgentConversationLaunch::Resume { .. } | AgentConversationLaunch::Fork { .. }
        )
        && observation.as_ref().is_some_and(|observation| {
            matches!(
                observation.transport,
                AgentObservationLaunchTransport::DaemonOwnedBridge { .. }
            )
        });
    let interactive_template = mcp.as_ref().and_then(|mcp| mcp.instructions);
    let interactive_provider_instructions = interactive_template.map(|template| template.body());
    let base_provider_instructions =
        explicit_provider_instructions.or(interactive_provider_instructions);
    // A managed Task worktree adds its visible instructions after whatever the
    // launch already delivers, through the same provider channel.
    let task_worktree_instructions =
        task_worktree_instructions.filter(|_| matches!(agent_id, "claude" | "codex"));
    let composed_instructions =
        task_worktree_instructions.map(|task_worktree| match base_provider_instructions {
            Some(base) => format!("{}\n\n{}", base.trim_end(), task_worktree.body()),
            None => task_worktree.body().to_owned(),
        });
    if composed_instructions
        .as_ref()
        .is_some_and(|instructions| instructions.len() > 64 * 1024)
    {
        return Err(InvocationError::InvalidDeveloperInstructions);
    }
    let provider_instructions = composed_instructions
        .as_deref()
        .or(explicit_provider_instructions);
    let delivered_provider_instructions =
        provider_instructions.or(interactive_provider_instructions);
    validate_agent_configuration(agent_id, model, permission, reasoning)?;
    let mut arguments = conversation_manifest_args(agent_id, conversation)?;
    if let Some(account) = account {
        arguments.extend(
            account
                .credential_args()
                .into_iter()
                .map(|arg| ResolvedArgument::exact(arg, "isolated account credentials")),
        );
    }
    if agent_id == "codex" {
        // Codex resume/fork can restore the conversation's recorded working
        // root instead of using only the child process cwd. Keep the provider's
        // effective root identical to the invocation-owned manifest target so
        // relocation cannot reopen the previous Task worktree.
        arguments.extend([
            ResolvedArgument::exact("-C", "working directory"),
            ResolvedArgument::exact(cwd, "working directory"),
        ]);
        if let Some(project_trust_override) =
            codex_config::project_trust_override(cwd, codex_project_trust)
                .map_err(|_| InvocationError::InvalidPromptBinding)?
        {
            arguments.extend([
                ResolvedArgument::exact("-c", "TermLoop-managed worktree trust"),
                ResolvedArgument::exact(project_trust_override, "TermLoop-managed worktree trust"),
            ]);
        }
    }
    if explicit_configuration
        || model != "default"
        || permission != "default"
        || reasoning != "default"
        || read_only_workspace
    {
        arguments.extend(
            model_args(agent_id, model)?
                .into_iter()
                .map(|argument| ResolvedArgument::exact(argument, "model selection")),
        );
        arguments.extend(
            reasoning_args(agent_id, reasoning)?
                .into_iter()
                .map(|argument| ResolvedArgument::exact(argument, "reasoning selection")),
        );
        // Remote resume and fork reject TUI permission overrides. Reapply the saved
        // selection through the App Server preparation carried by this payload.
        let permission_arguments =
            workspace_permission_args(agent_id, permission, read_only_workspace)?;
        // A print-mode run replaces the selection with its own policy below.
        if !inherits_codex_permissions && claude_print.is_none() {
            arguments.extend(
                permission_arguments
                    .into_iter()
                    .map(|argument| ResolvedArgument::exact(argument, "permission selection")),
            );
        }
    }
    if let Some(observation) = observation.as_ref() {
        arguments.extend(observation_manifest_args(agent_id, observation));
    }
    if let Some(mcp) = mcp.as_ref() {
        arguments.extend(mcp_manifest_args(
            agent_id,
            mcp,
            provider_instructions.is_none(),
        )?);
    }
    // Claude keeps the source conversation's system prompt on `--fork-session`
    // and silently ignores a new `--append-system-prompt`. The launch-scoped
    // SessionStart hook can still add context, so a Claude fork hands its
    // instructions to that hook instead of an argument Claude would drop.
    let session_start_context = provider_instructions.filter(|_| {
        agent_id == "claude"
            && matches!(conversation, AgentConversationLaunch::Fork { .. })
            && observation.as_ref().is_some_and(|observation| {
                matches!(
                    observation.transport,
                    AgentObservationLaunchTransport::InlineSettings { .. }
                )
            })
    });
    if let Some(instructions) = provider_instructions.filter(|_| session_start_context.is_none()) {
        match agent_id {
            "codex" => {
                let instructions = serde_json::to_string(instructions)
                    .map_err(|_| InvocationError::InvalidDeveloperInstructions)?;
                arguments.extend([
                    ResolvedArgument::exact("-c", "persistent assistant instructions"),
                    ResolvedArgument::exact(
                        format!("developer_instructions={instructions}"),
                        "persistent assistant instructions",
                    ),
                ]);
            }
            "claude" => arguments.extend([
                ResolvedArgument::exact(
                    "--append-system-prompt",
                    "persistent assistant instructions",
                ),
                ResolvedArgument::exact(instructions, "persistent assistant instructions"),
            ]),
            _ => return Err(InvocationError::UnsupportedAgent(agent_id.to_owned())),
        }
    }
    let native_image_paste = pastes_image_attachments_natively(agent_id, attachments);
    if agent_id == "codex" {
        for attachment in attachments {
            arguments.push(ResolvedArgument::exact(
                "--image",
                "Quick Action image attachment",
            ));
            arguments.push(ResolvedArgument::sensitive_path(
                attachment.file_path.clone(),
                "Quick Action image attachment path",
            ));
        }
    } else if agent_id == "claude" && !native_image_paste {
        for attachment in attachments {
            let directory = Path::new(&attachment.file_path)
                .parent()
                .expect("validated Quick Action attachment parent");
            arguments.push(ResolvedArgument::exact(
                "--add-dir",
                "Quick Action image attachment access",
            ));
            arguments.push(ResolvedArgument::sensitive_path(
                directory.to_string_lossy(),
                "Quick Action image attachment directory",
            ));
        }
    }
    if agent_id == "codex" {
        // A Codex update notice is an interactive startup modal that appears
        // before the TUI connects to its App Server. TermLoop-controlled
        // launches cannot answer that provider-owned prompt during automatic
        // resume, so keep update discovery out of every invocation manifest.
        arguments.extend([
            ResolvedArgument::exact("-c", "non-interactive provider startup"),
            ResolvedArgument::exact(
                CODEX_DISABLE_STARTUP_UPDATE_CHECK,
                "non-interactive provider startup",
            ),
        ]);
    }

    if let Some(enabled) = workspace_network {
        if agent_id != "codex" {
            return Err(InvocationError::UnsupportedAgent(agent_id.into()));
        }
        // Remote resume and fork reject permission overrides even in -c config.
        // The App Server preparation owns this setting for resumed threads.
        if !inherits_codex_permissions {
            arguments.extend([
                ResolvedArgument::exact("-c", "workspace sandbox network policy"),
                ResolvedArgument::exact(
                    format!("sandbox_workspace_write.network_access={enabled}"),
                    "workspace sandbox network policy",
                ),
            ]);
        }
    }
    if let Some(percent) = codex_compact_threshold {
        arguments.extend(
            codex_auto_compaction_args(percent)
                .into_iter()
                .map(|argument| ResolvedArgument::exact(argument, "auto-compaction threshold")),
        );
    }
    if let Some(policy) = execution {
        apply_execution_policy(agent_id, &mut arguments, policy)?;
    }
    if read_only_workspace && agent_id == "claude" {
        arguments.extend(
            READ_ONLY_DISALLOWED_CLAUDE_TOOLS
                .into_iter()
                .map(|argument| ResolvedArgument::exact(argument, "read-only workspace")),
        );
    }
    if let Some(print) = claude_print {
        apply_claude_print_policy(
            &mut arguments,
            print,
            mcp.as_ref().map(|mcp| mcp.server_name),
            approved_tools,
            approved_external_tools,
            claude_account_services,
        )?;
    } else if let Some(mcp) = mcp.as_ref() {
        apply_tool_approvals(
            agent_id,
            &mut arguments,
            mcp.server_name,
            approved_tools,
            approved_external_tools,
        )?;
    } else if !approved_tools.is_empty() || !approved_external_tools.is_empty() {
        return Err(InvocationError::InvalidMcpEndpoint);
    }

    if let Some(seconds) = mcp_tool_timeout_seconds {
        let server = mcp
            .as_ref()
            .ok_or(InvocationError::InvalidMcpEndpoint)?
            .server_name;
        if agent_id == "codex" {
            arguments.extend([
                ResolvedArgument::exact("-c", "wait for long TermLoop tool calls"),
                ResolvedArgument::exact(
                    format!("mcp_servers.{server}.tool_timeout_sec={seconds}"),
                    "wait for long TermLoop tool calls",
                ),
            ]);
        }
    }

    let cargo_shard_key = observation
        .as_ref()
        .map(|observation| observation.session_id);
    let mut environment = agent_launch_environment(cwd, cargo_shard_key);
    if let Some(directory) = executable_directory {
        environment = environment.with_explicit("PATH", directory);
    }
    if let Some(account) = account {
        environment = account.apply_environment(environment);
    }
    if observation.as_ref().is_some_and(|observation| {
        observation_environment_conflicts(agent_id, observation.transport, &environment)
    }) {
        return Err(InvocationError::ObservationConfigurationConflict);
    }
    if let Some(observation) = observation.as_ref() {
        match observation.transport {
            AgentObservationLaunchTransport::InlineSettings { .. }
            | AgentObservationLaunchTransport::EnvironmentSettingsPath { .. } => {
                environment = environment
                    .with_explicit("TERMLOOP_SESSION_ID", observation.session_id)
                    .with_explicit("TERMLOOP_AGENT_ID", agent_id)
                    .with_explicit("TERMLOOP_HOOK_ENDPOINT", observation.endpoint)
                    .with_explicit("TERMLOOP_HOOK_TOKEN", observation.token);
            }
            AgentObservationLaunchTransport::DaemonOwnedBridge { .. } => {}
        }
        if let AgentObservationLaunchTransport::EnvironmentSettingsPath { variable, path, .. } =
            observation.transport
        {
            environment = environment.with_explicit(variable, path);
        }
    }
    let mcp_is_present = mcp.is_some();
    if let Some(mcp) = mcp {
        environment = environment.with_explicit("TERMLOOP_MCP_TOKEN", mcp.token);
    }
    if let Some(settings) = auto_compaction.filter(|_| agent_id == "claude") {
        environment = environment.with_explicit(
            CLAUDE_AUTO_COMPACT_WINDOW_VARIABLE,
            settings.claude_window_tokens.to_string(),
        );
    }
    if let Some(seconds) = mcp_tool_timeout_seconds.filter(|_| agent_id == "claude") {
        let milliseconds = (u64::from(seconds) * 1_000).to_string();
        environment = environment
            .with_explicit(CLAUDE_MCP_TOOL_TIMEOUT_VARIABLE, &milliseconds)
            .with_explicit(CLAUDE_MCP_TOOL_IDLE_TIMEOUT_VARIABLE, &milliseconds);
    }
    // Print mode starts before a server is connected and may never see its
    // tools. The launch's own is waited for with `sleep`, where there is a
    // shell.
    let cannot_wait =
        claude_print.is_some_and(|print| mcp_is_present && !print.tools.contains(&"Bash"));
    if claude_account_services || cannot_wait {
        environment = environment.with_explicit(CLAUDE_MCP_NONBLOCKING_VARIABLE, "0");
    }
    if claude_print.is_some() && agent_id == "claude" {
        environment = environment.with_explicit(CLAUDE_NO_GIT_SNAPSHOT_VARIABLE, "1");
    }
    if let Some(context) = session_start_context {
        environment = environment.with_explicit(
            termloop_agents::CLAUDE_SESSION_START_CONTEXT_VARIABLE,
            context,
        );
    }

    // One resolution against the exact launch environment feeds both
    // projections of this manifest: the inspector's visible target and the
    // private spawn tuple composed in `into_payload`. Capability discovery in
    // `agents` shares the same `resolve_agent_cli` seam, so the probed CLI and
    // the launched CLI can never disagree.
    let target = termloop_agents::resolve_agent_cli(agent_id, &environment)
        .map_err(|error| agent_cli_error(agent_id, error))?;
    let executable = launch_target_utf8(agent_id, &target)?;
    if target.kind() == termloop_platform::LaunchTargetKind::WindowsCmdScript {
        // `cmd.exe` ends its command line at the first line break, so a `.cmd`
        // shim would receive only the first line of multi-line instructions
        // and none of the arguments after them.
        for argument in &mut arguments {
            argument.join_lines();
        }
    }
    if agent_id == "opencode" {
        configure_opencode_launch(
            &target,
            &mut arguments,
            &mut environment,
            model,
            permission,
            reasoning,
        );
    }

    // OpenCode accepts its first message through --prompt. Codex submits image
    // prompts through argv too. Neither should receive a second terminal turn.
    let prompt_argument =
        agent_id == "opencode" || (agent_id == "codex" && !attachments.is_empty());
    let prompt_delivery = if prompt_argument {
        "providerPromptArgument"
    } else {
        "terminalInput"
    };
    if agent_id == "opencode"
        && let Some(prompt) = prompt
    {
        arguments.push(ResolvedArgument::exact(
            format!("--prompt={prompt}"),
            "initial prompt",
        ));
    } else if prompt_argument && let Some(prompt) = prompt {
        arguments.extend([
            ResolvedArgument::exact("--", "initial prompt separator"),
            ResolvedArgument::exact(prompt, "initial prompt accompanying image attachments"),
        ]);
    }
    let delivered = prompt.unwrap_or_default().to_owned();
    let provenance_delivery = if prompt.is_some() {
        delivered.as_str()
    } else {
        delivered_provider_instructions.unwrap_or(delivered.as_str())
    };
    let terminal_delivery = prompt.map(|_| format!("{delivered}\r")).unwrap_or_default();
    let mut content_parts = prompt
        .map(|_| {
            vec![content_part(
                "first-message",
                "firstMessage",
                format!("resources/prompts/{}", template.id),
                prompt_delivery,
                &delivered,
            )]
        })
        .unwrap_or_default();
    if let Some(instructions) = base_provider_instructions {
        content_parts.push(content_part(
            if explicit_provider_instructions.is_some() {
                "persistent-assistant-instructions"
            } else {
                "interactive-session-protocol"
            },
            if explicit_provider_instructions.is_some() {
                "providerInstructions"
            } else {
                "developerInstructions"
            },
            {
                let source = provider_instructions_source
                    .or(interactive_template)
                    .ok_or(InvocationError::UnprovenancedPrompt)?;
                format!("resources/prompts/{}@{}", source.id, source.version)
            },
            instruction_delivery(agent_id),
            instructions,
        ));
    }
    if let Some(task_worktree) = task_worktree_instructions {
        content_parts.push(content_part(
            "task-worktree-instructions",
            "providerInstructions",
            format!(
                "resources/prompts/{}@{}",
                task_worktree.id, task_worktree.version
            ),
            instruction_delivery(agent_id),
            task_worktree.body(),
        ));
    }
    content_parts.extend(attachments.iter().enumerate().map(|(index, attachment)| {
        InspectableContentPart {
            id: format!("image-attachment-{}", index + 1),
            kind: "imageAttachment",
            source: format!("quickAction.attachment:{}", attachment.attachment_id),
            scope: "launch",
            delivery: if agent_id == "codex" {
                "providerImageArgument"
            } else if native_image_paste {
                "terminalImagePaste"
            } else {
                "terminalPathReference"
            },
            content: format!(
                "{} · {}×{} · {} bytes",
                attachment.media_type, attachment.width, attachment.height, attachment.byte_length
            ),
            byte_length: attachment.byte_length as usize,
            digest: attachment.sha256.clone(),
        }
    }));
    let inspectable_arguments = arguments
        .iter()
        .enumerate()
        .map(|(position, argument)| argument.inspect(position))
        .collect();
    let mut inspectable = InspectableLaunchManifest {
        digest: String::new(),
        target: InspectableLaunchTarget {
            account_id: account.map(|account| account.account_id.clone()),
            account_name: account.map(|account| account.name.clone()),
            agent_id: agent_id.to_owned(),
            executable,
            model: model.to_owned(),
            permission: permission.to_owned(),
            reasoning: reasoning.to_owned(),
            cwd: cwd.to_owned(),
            conversation: conversation_kind,
        },
        provenance: InspectableProvenance {
            template_ref: template.id.to_owned(),
            template_version: template.version,
            authored_digest: content_digest(template.authored_body),
            delivered_digest: content_digest(provenance_delivery),
        },
        content_parts,
        transport: if prompt.is_some() {
            transport(
                prompt_delivery,
                if prompt_argument {
                    &delivered
                } else {
                    &terminal_delivery
                },
            )
        } else if let Some(instructions) = delivered_provider_instructions {
            transport(
                if agent_id == "codex" {
                    "codexDeveloperInstructions"
                } else {
                    "claudeAppendedSystemPrompt"
                },
                instructions,
            )
        } else {
            transport("none", "")
        },
        arguments: inspectable_arguments,
        environment: inspect_environment(&environment),
        generated_files: observation
            .as_ref()
            .and_then(|observation| match observation.transport {
                AgentObservationLaunchTransport::InlineSettings {
                    content,
                    inspectable_content,
                } => Some(vec![redacted_generated_file(
                    "launch-scoped observation settings",
                    "inline settings argument",
                    "inline; no filesystem artifact",
                    inspectable_content,
                    content,
                )]),
                AgentObservationLaunchTransport::EnvironmentSettingsPath {
                    content,
                    inspectable_content,
                    ..
                } => Some(vec![redacted_generated_file(
                    "launch-scoped observation settings",
                    "<redacted runtime settings path>",
                    "private runtime settings overlay",
                    inspectable_content,
                    content,
                )]),
                AgentObservationLaunchTransport::DaemonOwnedBridge { .. } => None,
            })
            .unwrap_or_default(),
        limitations: provider_limitations(agent_id, inherits_codex_permissions),
    };
    finalize_digest(&mut inspectable);
    Ok(ResolvedLaunchManifest {
        target,
        arguments,
        environment,
        provenance: Provenance {
            template_ref: template.id.to_owned(),
            template_version: template.version,
        },
        codex_app_server_developer_instructions: if agent_id == "codex" {
            delivered_provider_instructions.map(str::to_owned)
        } else {
            None
        },
        codex_runtime_policy: CodexRuntimePolicy {
            approved_tools: approved_tools.iter().map(|s| (*s).to_owned()).collect(),
            approved_external_tools: approved_external_tools
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            workspace_network,
            post_turn_compact_threshold_percent: codex_compact_threshold,
        },
        codex_resume_permissions: if inherits_codex_permissions {
            let (resume_ref, fork) = match conversation {
                AgentConversationLaunch::Resume { resume_ref } => (resume_ref, false),
                AgentConversationLaunch::Fork { source_ref } => (source_ref, true),
                _ => unreachable!("remote resume or fork was checked"),
            };
            let mode = match permission {
                _ if read_only_workspace => termloop_agents::CodexPermissionMode::Plan,
                "default" => termloop_agents::CodexPermissionMode::Default,
                "acceptEdits" => termloop_agents::CodexPermissionMode::AcceptEdits,
                "plan" => termloop_agents::CodexPermissionMode::Plan,
                "bypassPermissions" => termloop_agents::CodexPermissionMode::BypassPermissions,
                _ => {
                    return Err(InvocationError::UnsupportedPermission {
                        agent_id: agent_id.into(),
                        permission: permission.into(),
                    });
                }
            };
            let request = termloop_agents::CodexResumePermissions::new(
                &resume_ref.native_session_id,
                cwd,
                mode,
            )
            .ok_or(InvocationError::InvalidResumeReference)?
            .with_configuration(model, reasoning)
            .with_workspace_network(workspace_network);
            Some(if fork { request.for_fork() } else { request })
        } else {
            None
        },
        initial_input: prompt
            .filter(|_| !prompt_argument)
            .map(|_| {
                if native_image_paste {
                    InitialInputDelivery::submitted_after_image_references(attachments, &delivered)
                } else {
                    InitialInputDelivery::submitted(&delivered)
                }
            })
            .transpose()?,
        inspectable,
        bindings: vec![],
        delivered_prompt: prompt.map(|_| delivered),
    })
}

/// Only Claude and Codex reach the provider-instruction channel.
fn instruction_delivery(agent_id: &str) -> &'static str {
    match agent_id {
        "codex" => "codexDeveloperInstructions",
        "claude" => "claudeAppendedSystemPrompt",
        _ => unreachable!("provider instructions are limited to Claude and Codex"),
    }
}
