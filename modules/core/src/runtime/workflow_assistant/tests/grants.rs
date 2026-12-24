//! What Apply allows, and that nothing else does.

use super::*;
use crate::outside_services::tests::{QUERY, SEND, account};

/// Tells Dana with a tool after a yes, and asks an agent that reads a whole
/// service.
fn tells_and_reads(talk: &Talk) -> Value {
    let mut steps = talk.kept_steps();
    steps[0]["onYesActions"] = json!([{
        "kind": "agent", "name": "Tell Dana", "instructions": "Write Dana in Chat.",
        "tools": [SEND],
    }]);
    steps.push(json!({
        "id": "used", "title": "Used without errors?", "completeWhen": "It was called.",
        "teamAgentId": "usage-checker",
    }));
    json!({
        "title": "Tell Dana and look at the logs",
        "workflow": {"steps": steps},
        "teamAgents": [{
            "id": "usage-checker", "name": "Usage Checker", "description": "Reads logs",
            "instructions": "Look at development.", "provider": "claude",
            "outsideTools": ["New Logs"],
        }],
    })
}

fn allowed(talk: &Talk) -> (Value, Value) {
    let runtime = &talk.run.runtime;
    (
        runtime.allowed_outside_tools()["allowed"].clone(),
        runtime.allowed_outside_services(),
    )
}

#[test]
fn an_admin_sees_and_applies_exactly_what_the_proposal_needs() {
    let mut talk = Talk::asked("Tell Dana, then check the logs");
    talk.runtime()
        .note_outside_services(Ok(account("needs-auth")), now());
    let read = talk.read();
    assert_eq!(read["connectedServices"][0]["name"], "claude.ai Chat");
    assert_eq!(read["connectedServices"][0]["tools"], json!([SEND]));
    assert_eq!(
        read["connectedServices"][1],
        json!({"name": "claude.ai New Logs", "connected": false})
    );
    let proposal = tells_and_reads(&talk);
    let answer = talk.propose(proposal);
    assert_eq!(answer["status"], "delivered", "{answer}");
    let content = talk.view()["proposal"]["content"].clone();
    assert_eq!(content["outsideTools"], json!([SEND]));
    assert_eq!(content["outsideServices"], json!(["New Logs"]));
    assert_eq!(
        content["teamAgents"][0]["outsideServices"],
        json!(["New Logs"])
    );
    // Trying it allowed nothing.
    assert_eq!(allowed(&talk), (json!([]), json!([])));

    assert_eq!(talk.decide("apply")["accepted"], true);
    assert_eq!(allowed(&talk), (json!([SEND]), json!(["New Logs"])));
    assert!(
        talk.view()["proposal"]["content"]
            .get("outsideTools")
            .is_none()
    );
}

#[test]
fn when_saving_fails_nothing_is_allowed() {
    let mut talk = Talk::asked("Tell Dana, then check the logs");
    talk.read();
    let proposal = tells_and_reads(&talk);
    assert_eq!(talk.propose(proposal)["status"], "delivered");
    let before = talk.playbook();
    let conversation = talk
        .run
        .runtime
        .store
        .workflow_assistant_conversation(&talk.run.project)
        .unwrap()
        .clone();
    // Its content cannot be saved any more: the step names no agent there is.
    let mut broken = conversation;
    let proposal = broken.proposal.as_mut().unwrap();
    proposal.content = proposal.content.replace(
        r#""teamAgentId":"usage-checker""#,
        r#""teamAgentId":"nobody""#,
    );
    talk.runtime().keep_conversation(broken).unwrap();
    let answer = talk.decide("apply");
    assert_eq!(answer["accepted"], false, "{answer}");
    assert_eq!(answer["refusal"], "invalid");
    assert_eq!(allowed(&talk), (json!([]), json!([])));
    assert_eq!(talk.playbook(), before);
}

#[test]
fn a_tool_taken_back_after_the_proposal_is_not_allowed_by_applying_it() {
    let mut talk = Talk::asked("Tell Dana, then check the logs");
    talk.runtime()
        .handle(
            "outsideTool.update",
            json!({"allowed": [SEND], "expectedRevision": 0}),
        )
        .unwrap();
    talk.read();
    let proposal = tells_and_reads(&talk);
    assert_eq!(talk.propose(proposal)["status"], "delivered");
    // The admin saw that only the service is new.
    let content = talk.view()["proposal"]["content"].clone();
    assert!(content.get("outsideTools").is_none(), "{content}");
    talk.runtime()
        .handle(
            "outsideTool.update",
            json!({"allowed": [], "expectedRevision": 1}),
        )
        .unwrap();
    assert_eq!(talk.decide("apply")["accepted"], false);
    assert_eq!(allowed(&talk), (json!([]), json!([])));
}

#[test]
fn names_the_account_shows_to_be_wrong_are_sent_back() {
    let mut talk = Talk::asked("Check the logs");
    talk.runtime()
        .note_outside_services(Ok(account("connected")), now());
    talk.read();
    let mut proposal = tells_and_reads(&talk);
    let refused = talk.propose(proposal.clone());
    assert!(
        refused["reason"].as_str().unwrap().contains("exact tools"),
        "{refused}"
    );
    proposal["teamAgents"][0]["outsideTools"] = json!(["mcp__claude_ai_New_Logs__guess"]);
    let refused = talk.propose(proposal.clone());
    assert!(
        refused["reason"].as_str().unwrap().contains("no connected"),
        "{refused}"
    );
    proposal["teamAgents"][0]["outsideTools"] = json!([QUERY]);
    assert_eq!(talk.propose(proposal)["status"], "delivered");
}

#[test]
fn saving_outside_apply_still_refuses_what_is_not_allowed() {
    let mut talk = Talk::new();
    let agent = json!({
        "id": "pr-reviewer", "name": "Reviewer", "description": "Reviews",
        "instructions": "Look.", "provider": "claude", "model": null, "reasoning": null,
        "outsideServices": ["New Logs"],
        "expectedRevision": talk.run.runtime.store.team_agents().revision,
    });
    let refused = talk.runtime().handle("teamAgent.update", agent.clone());
    assert!(matches!(refused, Err(CoreError::InvalidParams(ref why)) if why.contains("New Logs")));
    talk.runtime()
        .handle(
            "outsideTool.update",
            json!({"allowed": [], "allowedServices": ["New Logs"], "expectedRevision": 0}),
        )
        .unwrap();
    talk.runtime().handle("teamAgent.update", agent).unwrap();
    // A client that does not know services leaves them as they are.
    talk.runtime()
        .handle(
            "outsideTool.update",
            json!({"allowed": [SEND], "expectedRevision": 1}),
        )
        .unwrap();
    assert_eq!(allowed(&talk), (json!([SEND]), json!(["New Logs"])));
    for wrong in ["*", "mcp__new_logs", " New Logs", "termloop"] {
        assert!(
            talk.runtime()
                .handle(
                    "outsideTool.update",
                    json!({"allowed": [], "allowedServices": [wrong], "expectedRevision": 2}),
                )
                .is_err(),
            "{wrong}"
        );
    }
}
