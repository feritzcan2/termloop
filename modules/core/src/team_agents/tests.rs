use super::*;
use crate::companion_integrations::playbook_runtime::tests::pipeline_runtime_with_steward;
use termloop_store::{Store, issue_core_write_authority_for_composition};

fn draft(name: &str, revision: u64) -> Value {
    json!({
        "name": name,
        "description": "Checks the release",
        "instructions": "Check the release notes.",
        "provider": "codex",
        "model": "gpt-6-sol",
        "reasoning": "high",
        "permission": "read",
        "expectedRevision": revision,
    })
}

fn update(id: &str, name: &str, revision: u64) -> Value {
    let mut params = draft(name, revision);
    params["id"] = json!(id);
    params
}

fn message(result: Result<Value, CoreError>) -> String {
    match result {
        Err(CoreError::InvalidParams(message)) => message,
        other => panic!("expected a refusal: {other:?}"),
    }
}

/// Names `agent_id` on the first step of the Project's Playbook, through the
/// command a client uses.
fn attach(runtime: &mut CoreRuntime, project: &str, agent_id: &str) -> Result<Value, CoreError> {
    attach_with_fixer(runtime, project, agent_id, None)
}

fn attach_with_fixer(
    runtime: &mut CoreRuntime,
    project: &str,
    agent_id: &str,
    fixer: Option<&str>,
) -> Result<Value, CoreError> {
    let current = runtime
        .get_playbook(json!({ "projectId": project }))
        .unwrap();
    let playbook = &current["playbook"];
    let milestone = json!({
        "id": "pr-open",
        "title": "Reviewed",
        "gate": "automatic",
        "completeWhen": "The pull request is reviewed.",
        "whileWaiting": { "mode": "off", "instructions": "" },
        "retryDelaySeconds": 600,
        "approver": null,
        "deterministicCheck": null,
        "agentReport": "off",
        "teamAgentId": agent_id,
        "fixerTeamAgentId": fixer,
    });
    let document = json!({
        "projectId": project,
        "activePipelineName": "Ship",
        "milestones": [milestone],
        "savedPipelines": [],
        "expectedPlaybookRevision": playbook["revision"],
        "expectedRevision": runtime.state_revision(),
    });
    let ids = (0..4).map(|_| uuid::Uuid::new_v4().to_string()).collect();
    runtime.update_playbook(document, ids, 1)
}

#[test]
fn a_fresh_server_has_both_built_ins_once_and_an_edit_survives_restart() {
    let (mut runtime, root, _) = pipeline_runtime_with_steward(false);
    let listed = runtime.handle("teamAgent.list", json!({})).unwrap();
    assert_eq!(listed["revision"], 0);
    let agents = listed["agents"].as_array().unwrap();
    assert_eq!(
        agents
            .iter()
            .map(|agent| &agent["name"])
            .collect::<Vec<_>>(),
        ["PR Reviewer", "Environment Verifier"]
    );
    for agent in agents {
        assert_eq!(agent["builtIn"], true);
        assert_eq!(agent["permission"], "read");
        assert_eq!(agent["attachments"], json!([]));
        assert!(!agent["instructions"].as_str().unwrap().contains('#'));
    }
    // Every built-in is itself a valid saved agent, and saving it unedited
    // stores nothing.
    for agent in termloop_invocation::built_in_team_agents() {
        assert!(agent.is_valid());
        let mut same = serde_json::to_value(&agent).unwrap();
        same["expectedRevision"] = json!(0);
        assert_eq!(runtime.update_team_agent(same).unwrap()["revision"], 0);
    }
    assert!(runtime.store.team_agents().is_unused());

    let saved = runtime
        .handle("teamAgent.update", update("pr-reviewer", "Reviewer", 0))
        .unwrap();
    assert_eq!(saved["revision"], 1);
    assert_eq!(saved["agent"]["builtIn"], true);
    drop(runtime);

    let reopened = CoreRuntime::new(
        Store::open(root.join("state.json")).unwrap(),
        issue_core_write_authority_for_composition(),
        termloop_terminal::TerminalService::default(),
        2,
    )
    .unwrap();
    let agents = reopened.list_team_agents()["agents"].clone();
    assert_eq!(agents.as_array().unwrap().len(), 2);
    assert_eq!(agents[0]["id"], "pr-reviewer");
    assert_eq!(agents[0]["name"], "Reviewer");
    assert_eq!(agents[1]["name"], "Environment Verifier");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn saving_an_agent_checks_its_content_name_and_revision() {
    let (mut runtime, root, _) = pipeline_runtime_with_steward(false);
    let created = runtime
        .create_team_agent(draft("Release\tChecker", 0))
        .unwrap();
    assert_eq!(created["revision"], 1);
    assert_eq!(created["agent"]["name"], "Release Checker");
    assert_eq!(created["agent"]["builtIn"], false);
    let id = created["agent"]["id"].as_str().unwrap().to_owned();

    // A repeated request is refused rather than adding a second agent.
    assert!(matches!(
        runtime.create_team_agent(draft("Release Checker", 0)),
        Err(CoreError::RevisionConflict)
    ));
    assert!(matches!(
        runtime.update_team_agent(update(&id, "Late", 0)),
        Err(CoreError::RevisionConflict)
    ));
    // The same content again commits nothing.
    let before = runtime.state_revision();
    let same = runtime
        .update_team_agent(update(&id, "Release Checker", 1))
        .unwrap();
    assert_eq!(same["revision"], 1);
    assert_eq!(runtime.state_revision(), before);

    assert!(message(runtime.create_team_agent(draft("pr reviewer", 1))).contains("already named"));
    assert!(matches!(
        runtime.update_team_agent(update("agent-gone", "Gone", 1)),
        Err(CoreError::NotFound)
    ));
    for (field, value) in [
        ("name", json!(" ")),
        ("instructions", json!("")),
        ("instructions", json!("x".repeat(8 * 1024 + 1))),
        ("provider", json!("gemini")),
        ("model", json!("opus")),
        ("reasoning", json!("thinking")),
        ("permission", json!("admin")),
        ("extra", json!(true)),
    ] {
        let mut params = draft("Other", 1);
        params[field] = value;
        assert!(
            matches!(
                runtime.create_team_agent(params),
                Err(CoreError::InvalidParams(_))
            ),
            "{field}"
        );
    }
    assert_eq!(runtime.store.team_agents().revision, 1);

    // Running commands is a permission an agent can be given.
    let mut running = draft("Test Runner", 1);
    running["permission"] = json!("run");
    let created = runtime.create_team_agent(running).unwrap();
    assert_eq!(created["agent"]["permission"], "run");

    // The provider's defaults are stored as no choice.
    let mut defaults = update(&id, "Release Checker", 2);
    defaults["model"] = json!("default");
    defaults["reasoning"] = json!("default");
    let saved = runtime.update_team_agent(defaults).unwrap();
    assert!(saved["agent"]["model"].is_null() && saved["agent"]["reasoning"].is_null());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_agent_in_use_or_built_in_is_not_deleted() {
    let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
    let created = runtime
        .create_team_agent(draft("Release Checker", 0))
        .unwrap();
    let id = created["agent"]["id"].as_str().unwrap().to_owned();
    attach(&mut runtime, &project, &id).unwrap();

    let listed = runtime.list_team_agents();
    assert_eq!(
        listed["agents"][2]["attachments"],
        json!([{
            "projectId": project,
            "projectName": "Pipeline",
            "milestoneId": "pr-open",
            "milestoneTitle": "Reviewed",
            "pipelineName": "Ship",
            "active": true,
            "role": "decides",
        }])
    );
    let refusal = message(runtime.delete_team_agent(json!({ "id": id, "expectedRevision": 1 })));
    assert!(
        refusal.contains("\"Reviewed\" in Pipeline (Ship)"),
        "{refusal}"
    );
    assert!(
        message(runtime.delete_team_agent(json!({ "id": "pr-reviewer", "expectedRevision": 1 })))
            .contains("built-in")
    );

    attach(&mut runtime, &project, "pr-reviewer").unwrap();
    assert!(matches!(
        runtime.delete_team_agent(json!({ "id": id, "expectedRevision": 0 })),
        Err(CoreError::RevisionConflict)
    ));
    let deleted = runtime
        .handle(
            "teamAgent.delete",
            json!({ "id": id, "expectedRevision": 1 }),
        )
        .unwrap();
    assert_eq!(deleted["revision"], 2);
    // Repeating the deletion finds nothing to delete.
    assert!(matches!(
        runtime.delete_team_agent(json!({ "id": id, "expectedRevision": 2 })),
        Err(CoreError::NotFound)
    ));
    // A Playbook cannot name it any more.
    assert!(message(attach(&mut runtime, &project, &id)).contains("step \"Reviewed\""));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn whoever_changes_a_pull_request_never_decides_about_it() {
    let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
    let mut writer = draft("Fixer", 0);
    writer["permission"] = json!("write");
    let created = runtime.create_team_agent(writer).unwrap();
    let fixer = created["agent"]["id"].as_str().unwrap().to_owned();

    for (decides, fixes, refused) in [
        (
            fixer.as_str(),
            None,
            "Whoever fixes a change never judges it",
        ),
        (
            "pr-reviewer",
            Some("pr-reviewer"),
            "names one agent as its judge and its fixer",
        ),
        (
            "pr-reviewer",
            Some("nobody"),
            "names an agent this server does not have",
        ),
    ] {
        let message = message(attach_with_fixer(&mut runtime, &project, decides, fixes));
        assert!(message.contains(refused), "{message}");
    }
    let reader = runtime.create_team_agent(draft("Reader", 1)).unwrap();
    let reader = reader["agent"]["id"].as_str().unwrap().to_owned();
    let refusal = message(attach_with_fixer(
        &mut runtime,
        &project,
        "pr-reviewer",
        Some(&reader),
    ));
    assert!(refusal.contains("without the permission to write code"));

    attach_with_fixer(&mut runtime, &project, &reader, Some(&fixer)).unwrap();
    let shown = runtime
        .get_playbook(json!({ "projectId": project }))
        .unwrap();
    assert_eq!(
        shown["playbook"]["milestones"][0]["fixerTeamAgentId"],
        json!(fixer)
    );
    // Neither agent can be edited into the other role while a step names it.
    let mut promoted = update(&reader, "Reader", 2);
    promoted["permission"] = json!("write");
    assert!(message(runtime.update_team_agent(promoted)).contains("cannot decide a step"));
    assert!(
        message(runtime.update_team_agent(update(&fixer, "Fixer", 2)))
            .contains("needs the permission to write code")
    );
    let used = message(runtime.delete_team_agent(json!({ "id": fixer, "expectedRevision": 2 })));
    assert!(used.contains("\"Reviewed\" in Pipeline (Ship)"), "{used}");
    let listed = runtime.list_team_agents();
    let role = |id: &str| {
        listed["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["id"] == id)
            .unwrap()["attachments"][0]["role"]
            .clone()
    };
    assert_eq!(
        (role(&reader), role(&fixer)),
        ("decides".into(), "fixes".into())
    );
    std::fs::remove_dir_all(root).unwrap();
}
