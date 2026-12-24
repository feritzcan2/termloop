//! Names saved before names had to be plain text can still be saved as they
//! are; a new or a changed one is refused.

use serde_json::{Value, json};
use termloop_core::{CoreError, CoreRuntime};
use termloop_store::Store;
use termloop_terminal::TerminalService;

fn open(path: &std::path::Path) -> CoreRuntime {
    CoreRuntime::new(
        Store::open(path).unwrap(),
        termloop_store::issue_core_write_authority_for_composition(),
        TerminalService::default(),
        1,
    )
    .unwrap()
}

fn refused(result: Result<Value, CoreError>) {
    assert!(
        matches!(&result, Err(CoreError::InvalidParams(message)) if message.contains("contains U+200B")),
        "{result:?}"
    );
}

#[test]
fn a_name_from_before_the_rule_stays_savable() {
    let root = std::env::temp_dir().join(format!("termloop-stored-names-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("state.json");
    let mut runtime = open(&path);
    let project = runtime
        .handle(
            "project.create",
            json!({ "name": "Demo", "folderPath": root }),
        )
        .unwrap()["id"]
        .clone();
    let step = |id: &str, kind: &str, title: &str| {
        json!({
            "id": id, "kind": kind, "title": title, "instructions": "Do it.",
            "agentId": null, "reuseStepId": null, "profileRef": null,
            "model": null, "permission": null, "reasoning": null
        })
    };
    let mut workflow = json!({
        "name": "OLD workflow", "coordinatorAgentId": "codex", "model": "default",
        "permission": "default", "reasoning": "default", "maxReviewCycles": 1,
        "steps": [step("implement", "implement", "OLD step")]
    });
    let mut run = json!({
        "name": "OLD server", "kind": "devServer", "command": "pnpm dev",
        "workingDirectory": ".", "env": [], "setupCommand": null,
        "setupPolicy": "oncePerWorktree", "urlAutoDetect": true,
        "fallbackUrls": [], "autoOpenFirstUrl": false
    });
    let mut agent = json!({
        "name": "OLD reviewer", "description": "Reviews", "category": "Quality",
        "instructions": "Review.", "agentId": "claude", "model": "default",
        "permission": "plan", "reasoning": "high", "expectedRevision": 0
    });
    let create = |runtime: &mut CoreRuntime, method: &str, draft: &Value| {
        let mut params = draft.clone();
        params["projectId"] = project.clone();
        params["expectedRevision"] = json!(runtime.state_revision());
        runtime.handle(method, params).unwrap()["configuration"]["id"].clone()
    };
    workflow["workflowId"] = create(&mut runtime, "workflow.configurationCreate", &workflow);
    run["configurationId"] = create(&mut runtime, "runConfiguration.create", &run);
    let library = runtime
        .handle("agent.profileCreate", agent.clone())
        .unwrap();
    agent["id"] = library["profiles"][4]["id"].clone();
    drop(runtime);

    // The state as an earlier version could have left it.
    let old = |text: String| text.replace("OLD ", "Old\u{200b} ");
    std::fs::write(&path, old(std::fs::read_to_string(&path).unwrap())).unwrap();
    let [mut workflow, mut run, mut agent] = [workflow, run, agent]
        .map(|draft| serde_json::from_str::<Value>(&old(draft.to_string())).unwrap());
    let mut runtime = open(&path);

    workflow["maxReviewCycles"] = json!(2);
    workflow["expectedRevision"] = json!(runtime.state_revision());
    let saved = runtime
        .handle("workflow.configurationUpdate", workflow.clone())
        .unwrap();
    assert_eq!(saved["configuration"]["name"], "Old\u{200b} workflow");
    assert_eq!(
        saved["configuration"]["steps"][0]["title"],
        "Old\u{200b} step"
    );
    let mut renamed = workflow.clone();
    renamed["name"] = json!("New\u{200b} workflow");
    refused(runtime.handle("workflow.configurationUpdate", renamed));
    workflow["steps"][0]["title"] = json!("New\u{200b} step");
    refused(runtime.handle("workflow.configurationUpdate", workflow));

    run["command"] = json!("pnpm start");
    run["expectedRevision"] = json!(runtime.state_revision());
    let saved = runtime
        .handle("runConfiguration.update", run.clone())
        .unwrap();
    assert_eq!(saved["configuration"]["name"], "Old\u{200b} server");
    run["name"] = json!("New\u{200b} server");
    refused(runtime.handle("runConfiguration.update", run));

    agent["category"] = json!("Release");
    agent["expectedRevision"] = json!(1);
    let saved = runtime
        .handle("agent.profileUpdate", agent.clone())
        .unwrap();
    assert_eq!(saved["profiles"][4]["name"], "Old\u{200b} reviewer");
    let mut created = agent.clone();
    created.as_object_mut().unwrap().remove("id");
    refused(runtime.handle("agent.profileCreate", created));
    agent["name"] = json!("New\u{200b} reviewer");
    refused(runtime.handle("agent.profileUpdate", agent));

    drop(runtime);
    std::fs::remove_dir_all(root).unwrap();
}
