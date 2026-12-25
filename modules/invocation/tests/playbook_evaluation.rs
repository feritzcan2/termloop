use termloop_domain::{AgentLaunchSelection, ResumeProvider, ResumeRef};
use termloop_invocation::{
    AgentConversationLaunch, AgentMcpLaunch, AgentMcpProfile, playbook_evaluator_for_conversation,
};

/// The delivered form of an asset file: its text without the provenance header.
fn asset_body(authored_body: &'static str) -> &'static str {
    termloop_invocation::PromptTemplate {
        id: "asset",
        version: 1,
        authored_body,
    }
    .body()
}

#[test]
fn evaluation_forks_apply_selected_model_and_permissions_with_visible_instructions() {
    for (provider, identity) in [
        ("claude", ResumeProvider::Claude),
        ("codex", ResumeProvider::Codex),
    ] {
        for permission in ["plan", "default", "acceptEdits", "bypassPermissions"] {
            let source =
                ResumeRef::for_provider(identity, "019f1dae-3bf3-73d1-b3c7-08ddbbd1f036".into())
                    .unwrap();
            let selection = AgentLaunchSelection {
                model: if provider == "codex" {
                    "gpt-6-luna"
                } else {
                    "haiku"
                }
                .into(),
                permission: permission.into(),
                ..Default::default()
            };
            let launch = playbook_evaluator_for_conversation(
                provider,
                "/tmp/task",
                &selection,
                AgentConversationLaunch::Fork {
                    source_ref: &source,
                },
                None,
                AgentMcpLaunch {
                    endpoint: "http://127.0.0.1:4567/mcp",
                    token: "private-test-token",
                    claude_config_path: "/tmp/agent-mcp.json",
                    profile: AgentMcpProfile::PlaybookEvaluator,
                },
                false,
            )
            .unwrap();
            assert_eq!(
                launch.provenance().template_ref,
                "builtin.agent.playbook-evaluator"
            );
            assert_eq!(launch.provenance().template_version, 12);
            assert_eq!(launch.inspectable_manifest().target.permission, permission);
            assert_eq!(
                launch.delivered_prompt().unwrap(),
                asset_body(include_str!(
                    "../../../resources/prompts/builtin.agent.playbook-evaluator.md"
                ))
            );
            let prompt = launch.delivered_prompt().unwrap();
            assert!(prompt.contains("600 UTF-8 bytes"));
            assert!(prompt.contains("`criteria`"));
            // A Claude evaluator can start its first turn before its MCP
            // server connects; the prompt makes it wait instead of giving up.
            assert!(prompt.contains("still be connecting"));
            assert!(prompt.contains("sleep 5"));
            // A pull request from any of the Task's own branches is its own.
            assert!(prompt.contains("`task.branches`"));
            assert!(prompt.contains("`pullRequests`"));
            assert!(prompt.contains("invalidArguments"));
            assert!(prompt.contains("retry the same check"));
            assert!(prompt.contains("Never repeat an accepted report"));
            assert!(
                prompt
                    .replace('\n', " ")
                    .contains("never re-derive, re-verify, or tighten it")
            );
            assert!(launch.args().iter().any(|arg| arg
                == if provider == "claude" {
                    "--fork-session"
                } else {
                    "fork"
                }));
            assert_eq!(launch.inspectable_manifest().target.model, selection.model);
            assert!(
                launch
                    .args()
                    .windows(2)
                    .any(|args| args == ["--model", selection.model.as_str()])
            );
            let bypass_flag = if provider == "codex" {
                "--dangerously-bypass-approvals-and-sandbox"
            } else {
                "--dangerously-skip-permissions"
            };
            assert_eq!(
                launch.args().iter().any(|arg| arg == bypass_flag),
                permission == "bypassPermissions"
            );
            let manifest = format!("{:?}", launch.inspectable_manifest());
            assert!(!manifest.contains("private-test-token"));
            assert!(!manifest.contains("019f1dae-3bf3-73d1-b3c7-08ddbbd1f036"));
        }
    }
}

#[test]
fn an_open_evaluation_reminder_is_visible_versioned_and_names_the_tools() {
    let prompt = termloop_invocation::playbook_evaluator_retry_prompt().unwrap();
    assert_eq!(
        prompt.provenance().template_ref,
        "builtin.agent.playbook-evaluator-retry"
    );
    assert_eq!(prompt.provenance().template_version, 1);
    assert_eq!(prompt.bindings().count(), 0);
    assert_eq!(
        prompt.delivered_prompt(),
        asset_body(include_str!(
            "../../../resources/prompts/builtin.agent.playbook-evaluator-retry.md"
        ))
        .trim_end()
    );
    let delivered = prompt.delivered_prompt().replace('\n', " ");
    assert!(delivered.contains("`playbook_evaluation_read`"));
    assert!(delivered.contains("`playbook_evaluation_complete`"));
    assert!(delivered.contains("does not concern `termloop_next`"));
    assert!(delivered.contains("does not send this reminder again"));
}
