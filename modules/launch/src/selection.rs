pub fn validate_agent_configuration(
    agent_id: &str,
    model: &str,
    permission: &str,
    reasoning: &str,
) -> Result<(), InvocationError> {
    if !termloop_agents::reasoning_for_model(agent_id, model).contains(&reasoning) {
        return Err(InvocationError::UnsupportedReasoning { agent_id: agent_id.into(), reasoning: reasoning.into() });
    }
    model_args(agent_id, model)?;
    permission_args(agent_id, permission)?;
    reasoning_args(agent_id, reasoning).map(|_| ())
}

fn model_args(agent_id: &str, model: &str) -> Result<Vec<String>, InvocationError> {
    match (agent_id, model) {
        ("claude" | "codex" | "gemini" | "opencode", "default") => Ok(vec![]),
        ("claude", "opus[1m]" | "fable" | "sonnet" | "haiku" | "opus")
        | (
            "codex",
            "gpt-6.3-astra" | "gpt-6.2-sol" | "gpt-6.2-astra" | "gpt-6.1-terra"
            | "gpt-6-astra" | "gpt-6.1-sol" | "gpt-6-sol" | "gpt-6-luna"
            | "gpt-5.6-sol" | "gpt-5.6-terra" | "gpt-5.6-luna" | "gpt-5.5" | "gpt-5.5-pro",
        ) => Ok(vec!["--model".into(), model.into()]),
        ("gemini", "auto" | "pro" | "flash" | "flash-lite") => Ok(vec!["-m".into(), model.into()]),
        ("opencode", "opencode-go/kimi-k2.7-code" | "opencode-go/glm-5.3-flash"
            | "opencode-go/minimax-m3" | "opencode-go/qwen3.7-plus"
            | "opencode-go/deepseek-v4.1-flash") => Ok(vec!["--model".into(), model.into()]),
        ("claude" | "codex" | "gemini" | "opencode", _) => Err(InvocationError::UnsupportedModel {
            agent_id: agent_id.to_owned(),
            model: model.to_owned(),
        }),
        _ => Err(InvocationError::UnsupportedAgent(agent_id.to_owned())),
    }
}

fn reasoning_args(agent_id: &str, reasoning: &str) -> Result<Vec<String>, InvocationError> {
    match (agent_id, reasoning) {
        ("claude" | "codex" | "gemini" | "opencode", "default") => Ok(vec![]),
        ("opencode", "low" | "high" | "max" | "none" | "thinking") => Ok(vec![]),
        ("claude", "low" | "medium" | "high" | "xhigh" | "max") => {
            Ok(vec!["--effort".into(), reasoning.into()])
        }
        ("codex", "low" | "medium" | "high" | "xhigh" | "max") => Ok(vec![
            "-c".into(),
            format!("model_reasoning_effort=\"{reasoning}\""),
        ]),
        ("claude" | "codex" | "gemini" | "opencode", _) => Err(InvocationError::UnsupportedReasoning {
            agent_id: agent_id.to_owned(),
            reasoning: reasoning.to_owned(),
        }),
        _ => Err(InvocationError::UnsupportedAgent(agent_id.to_owned())),
    }
}

/// Claude's file-editing tools, denied in a read-only workspace.
const READ_ONLY_DISALLOWED_CLAUDE_TOOLS: [&str; 2] = ["--disallowedTools", "Edit,Write,NotebookEdit"];

/// The permission arguments, held to the read-only sandbox for Codex in a
/// read-only workspace. A selection that never asks keeps never asking, so an
/// unattended agent cannot stall on an approval. Claude keeps its selection
/// and loses its editing tools instead.
fn workspace_permission_args(
    agent_id: &str,
    permission: &str,
    read_only_workspace: bool,
) -> Result<Vec<String>, InvocationError> {
    let selected = permission_args(agent_id, permission)?;
    if !read_only_workspace {
        return Ok(selected);
    }
    match (agent_id, permission) {
        ("claude", _) => Ok(selected),
        ("codex", "acceptEdits" | "bypassPermissions") => Ok(vec![
            "--sandbox".into(),
            "read-only".into(),
            "--ask-for-approval".into(),
            "never".into(),
        ]),
        ("codex", _) => permission_args(agent_id, "plan"),
        _ => Err(InvocationError::UnsupportedAgent(agent_id.to_owned())),
    }
}

fn permission_args(agent_id: &str, permission: &str) -> Result<Vec<String>, InvocationError> {
    let args = match (agent_id, permission) {
        ("claude", "default") => vec!["--permission-mode".into(), "default".into()],
        // Claude renamed accept-edits to `auto`. Passing the legacy name still
        // launches, but the TUI then labels the Session "accept edits" while
        // TermLoop calls it auto, and an unchanged mode reads as a mode the
        // user never picked. The stored selection keeps its contract value.
        ("claude", "acceptEdits") => vec!["--permission-mode".into(), "auto".into()],
        ("claude", "plan") => vec!["--permission-mode".into(), permission.into()],
        ("claude", "bypassPermissions") => vec!["--dangerously-skip-permissions".into()],
        ("codex", "default") => vec![],
        // `--approve-for-me` already selects the workspace-write sandbox.
        // Current Codex releases reject combining it with an explicit
        // `--sandbox workspace-write` argument.
        ("codex", "acceptEdits") => vec!["--approve-for-me".into()],
        ("codex", "plan") => vec![
            "--sandbox".into(),
            "read-only".into(),
            "--ask-for-approval".into(),
            "on-request".into(),
        ],
        ("codex", "bypassPermissions") => {
            vec!["--dangerously-bypass-approvals-and-sandbox".into()]
        }
        ("gemini", "default") => vec![],
        ("gemini", "acceptEdits") => {
            vec!["--approval-mode".into(), "auto_edit".into()]
        }
        ("gemini", "plan") => vec!["--approval-mode".into(), "plan".into()],
        ("gemini", "bypassPermissions") => {
            vec!["--approval-mode".into(), "yolo".into()]
        }
        ("opencode", "default") => vec![],
        ("opencode", "plan") => vec!["--agent".into(), "plan".into()],
        ("opencode", "bypassPermissions") => vec!["--auto".into()],
        ("claude" | "codex" | "gemini" | "opencode", _) => {
            return Err(InvocationError::UnsupportedPermission {
                agent_id: agent_id.to_owned(),
                permission: permission.to_owned(),
            });
        }
        _ => return Err(InvocationError::UnsupportedAgent(agent_id.to_owned())),
    };
    Ok(args)
}
