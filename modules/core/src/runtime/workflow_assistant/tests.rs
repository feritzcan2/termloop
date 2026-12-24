use serde_json::{Value, json};
use termloop_domain::{ChangeHistoryFailure, PlaybookDecisionActor};

use super::*;
use crate::runtime::playbook_evaluation::run_commands::tests::Run;
use crate::session_launch::{PlannedEvaluator, planned_evaluator};

mod continuation;
mod grants;

const TOKEN: &str = "assistant-token";

struct Talk {
    run: Run,
}

fn ada() -> PlaybookDecisionActor {
    PlaybookDecisionActor::Device {
        device_id: "0a".repeat(16),
        device_name: "Ada".into(),
    }
}

fn now() -> u64 {
    termloop_platform::current_epoch_ms()
}

impl Talk {
    fn new() -> Self {
        Self {
            run: Run::new("read"),
        }
    }

    fn runtime(&mut self) -> &mut CoreRuntime {
        &mut self.run.runtime
    }

    fn view(&self) -> Value {
        self.run
            .runtime
            .get_workflow_assistant(json!({"projectId": self.run.project}))
            .unwrap()["assistant"]
            .clone()
    }

    fn send(&mut self, text: &str) -> Value {
        let params = json!({"projectId": self.run.project, "text": text});
        self.runtime()
            .send_to_workflow_assistant(params, ada(), now())
            .unwrap()
    }

    /// The server starts the answer; its agent then holds `TOKEN`.
    fn start(&mut self) -> PlannedEvaluator {
        let (mut plans, changed) = self.runtime().plan_due_workflow_assistant(now());
        assert!(changed);
        assert_eq!(plans.len(), 1, "{:?}", self.view());
        let (turn_id, plan) = plans.remove(0);
        let planned = planned_evaluator(&plan);
        self.run.register_as(
            &planned.session_id,
            AgentMcpRole::WorkflowAssistant { turn_id },
            TOKEN,
        );
        planned
    }

    fn asked(text: &str) -> Self {
        let mut talk = Self::new();
        assert_eq!(talk.send(text)["accepted"], true);
        talk.start();
        talk
    }

    fn read(&mut self) -> Value {
        self.runtime().read_workflow_assistant(TOKEN).unwrap()
    }

    fn answer(&mut self, answer: Value) -> Value {
        self.runtime()
            .answer_workflow_assistant(TOKEN, answer, now())
            .unwrap()
    }

    fn propose(&mut self, proposal: Value) -> Value {
        self.answer(json!({"reply": "Here is what I suggest.", "proposal": proposal}))
    }

    fn decide(&mut self, method: &str) -> Value {
        let params = json!({
            "projectId": self.run.project,
            "proposalId": self.view()["proposal"]["id"],
        });
        if method == "apply" {
            self.runtime()
                .apply_workflow_proposal(params, ada(), now())
                .unwrap()
                .0
        } else {
            self.runtime().discard_workflow_proposal(params).unwrap()
        }
    }

    fn playbook(&self) -> Value {
        self.run.runtime.playbook_value(&self.run.project).unwrap()
    }

    /// Every step as it stands, by id alone.
    fn kept_steps(&self) -> Vec<Value> {
        self.playbook()["milestones"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| json!({"id": step["id"]}))
            .collect()
    }

    /// "Tests cover the change?", with a new agent that writes what is
    /// missing.
    fn tests_covered(&self) -> Value {
        let mut steps = self.kept_steps();
        steps.push(json!({
            "id": "tests-covered",
            "title": "Tests cover the change?",
            "checkId": "tests-cover-the-change",
            "teamAgentId": "pr-reviewer",
            "fixerTeamAgentId": "test-writer",
            "fixerJob": {"jobId": "write-missing-tests"},
        }));
        json!({
            "title": "Ask whether tests cover the change",
            "workflow": {"steps": steps},
            "teamAgents": [{
                "id": "test-writer",
                "name": "Test Writer",
                "description": "Writes missing tests",
                "instructions": "Write tests only.",
                "provider": "claude",
                "permission": "write",
            }],
        })
    }

    /// The versions, and which of them stands.
    fn versions(&mut self) -> (Vec<Value>, Value) {
        let params = json!({"projectId": self.run.project, "kind": "playbook"});
        let list = self
            .runtime()
            .handle("configuration.versionList", params)
            .unwrap();
        let versions = list["versions"].as_array().unwrap().clone();
        let active = versions
            .iter()
            .find(|version| version["id"] == list["activeVersionId"])
            .unwrap()
            .clone();
        (versions, active)
    }
}

#[test]
fn a_message_becomes_a_proposal_and_only_the_admins_apply_changes_anything() {
    let mut talk = Talk::new();
    let sent = talk.send("  Test yoksa yazdır.\r\nLütfen ");
    assert_eq!(sent["assistant"]["turn"]["state"], "waiting");
    assert_eq!(
        sent["assistant"]["messages"][0]["text"],
        "Test yoksa yazdır.\nLütfen"
    );
    assert_eq!(talk.send("Again")["refusal"], "busy");
    let planned = talk.start();
    assert!(planned.headless);
    assert_eq!(planned.permission, "plan");
    assert!(
        !planned
            .launch
            .delivered_prompt()
            .unwrap()
            .contains("yazdır")
    );
    assert!(!planned.launch.args().join(" ").contains(TOKEN));
    assert_eq!(talk.view()["turn"]["state"], "working");

    let read = talk.read();
    assert_eq!(
        read["conversation"][0]["text"],
        "Test yoksa yazdır.\nLütfen"
    );
    assert_eq!(read["canRunCommands"], false);
    assert!(read["lastProposal"].is_null());

    let before = (
        talk.playbook(),
        talk.runtime().list_team_agents(),
        talk.runtime().state_revision(),
    );
    let proposal = talk.tests_covered();
    let answer = talk.propose(proposal);
    assert_eq!(answer["status"], "delivered", "{answer}");
    // Checking it left no trace beside the conversation's own write.
    assert_eq!(talk.playbook(), before.0);
    assert_eq!(talk.runtime().list_team_agents(), before.1);
    assert_eq!(talk.runtime().state_revision(), before.2 + 1);

    let view = talk.view();
    assert_eq!(view["turn"]["state"], "answered");
    assert_eq!(view["messages"][1]["proposalId"], view["proposal"]["id"]);
    assert_eq!(view["proposal"]["state"], "open");
    assert_eq!(
        view["proposal"]["attention"],
        json!([{
            "kind": "permission",
            "teamAgentId": "test-writer",
            "teamAgentName": "Test Writer",
            "to": "write",
        }])
    );
    // The agent's part is over: its token opens nothing.
    assert!(talk.runtime().read_workflow_assistant(TOKEN).is_err());

    assert_eq!(talk.decide("apply")["accepted"], true);
    let step = talk.playbook()["milestones"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(step["fixerTeamAgentId"], "test-writer");
    assert_eq!(step["fixerJob"]["name"], "Write missing tests");
    assert!(
        step["completeWhen"]
            .as_str()
            .unwrap()
            .starts_with("Automated tests cover")
    );
    let view = talk.view();
    assert_eq!(view["proposal"]["state"], "applied");
    assert_eq!(view["proposal"]["appliedBy"]["deviceName"], "Ada");
    assert_eq!(talk.decide("apply")["refusal"], "notOpen");

    let (versions, active) = talk.versions();
    assert_eq!(active["appliedBy"]["deviceName"], "Ada");
    assert_eq!(active["summary"], "Test yoksa yazdır. Lütfen");
    assert_eq!(
        active["alsoChanged"],
        json!(["Team agent Test Writer added"])
    );
    assert_eq!(versions.len(), 2);

    // Going back restores the steps and leaves the new agent alone.
    let old = versions
        .iter()
        .find(|version| version["id"] != active["id"])
        .unwrap()["id"]
        .clone();
    let agents = talk.runtime().list_team_agents()["revision"].clone();
    let project = talk.run.project.clone();
    let plan = talk
        .runtime()
        .prepare_configuration_version_restore(json!({
            "projectId": project,
            "versionId": old,
            "expectedActiveVersionId": active["id"],
        }))
        .unwrap();
    talk.runtime()
        .apply_owned_configuration_application(plan, crate::AssistantAvailability::Proven, now())
        .unwrap();
    assert_eq!(talk.playbook()["milestones"], before.0["milestones"]);
    assert_eq!(talk.runtime().list_team_agents()["revision"], agents);
    assert_eq!(talk.versions().0.len(), 2);
}

#[test]
fn a_refused_proposal_is_corrected_at_most_twice() {
    let mut talk = Talk::asked("Do it");
    talk.read();
    let mut steps = talk.kept_steps();
    steps.push(json!({"id": "x", "title": "X", "checkId": "nothing"}));
    let wrong = json!({"title": "Wrong", "workflow": {"steps": steps}});
    let first = talk.propose(wrong.clone());
    assert_eq!(first["status"], "refused");
    assert_eq!(first["correctionsLeft"], 2);
    assert_eq!(
        first["reason"],
        "step \"X\": there is no ask or wait Job \"nothing\""
    );
    // What is no answer at all counts as well, and is named.
    let second = talk.answer(json!({"answer": "hm"}));
    assert_eq!(second["correctionsLeft"], 1);
    assert!(second["reason"].as_str().unwrap().contains("answer"));
    let last = talk.propose(wrong);
    assert_eq!(last["correctionsLeft"], 0);
    let view = talk.view();
    assert_eq!(view["turn"]["state"], "failed");
    assert_eq!(view["turn"]["failure"], "proposalInvalid");
    assert_eq!(view["turn"]["detail"], last["reason"]);
    assert!(view.get("proposal").is_none());
    assert!(talk.runtime().read_workflow_assistant(TOKEN).is_err());
}

#[test]
fn a_correction_in_time_is_delivered() {
    let mut talk = Talk::asked("Do it");
    talk.read();
    assert_eq!(
        talk.propose(json!({"title": "Nothing"}))["status"],
        "refused"
    );
    let proposal = talk.tests_covered();
    assert_eq!(talk.propose(proposal)["status"], "delivered");
}

#[test]
fn every_rule_of_a_playbook_is_told_to_the_agent_in_words() {
    let talk = Talk::new();
    let step = |extra: Value| {
        let mut step = json!({
            "id": "new", "title": "New", "completeWhen": "It works.", "teamAgentId": "pr-reviewer"
        });
        for (key, value) in extra.as_object().unwrap() {
            step[key] = value.clone();
        }
        step
    };
    let kept = talk.kept_steps();
    let with = |extra: Value| {
        let mut steps = kept.clone();
        steps.push(step(extra));
        json!({"title": "T", "workflow": {"steps": steps}})
    };
    let agent = |fields: Value| json!({"title": "T", "teamAgents": [fields]});
    let cases = [
        (
            with(json!({"fixerTeamAgentId": "pr-reviewer"})),
            "names one agent as its judge and its fixer",
        ),
        (
            with(json!({"fixerTeamAgentId": "environment-verifier"})),
            "without the permission to write code",
        ),
        (
            with(json!({"teamAgentId": "nobody"})),
            "an agent this server does not have",
        ),
        (
            with(
                json!({"deterministicCheck": {"kind": "changeReachedBranch"}, "teamAgentId": null}),
            ),
            "name the branch",
        ),
        (
            with(json!({"deterministicCheck": {"kind": "pullRequestMerged"}})),
            "TermLoop reads this answer itself",
        ),
        (
            with(json!({"onNoActions": [{"kind": "comment", "text": "{{token}}"}]})),
            "onNoActions",
        ),
        (
            with(json!({"onNo": {"kind": "goTo", "milestoneId": "gone"}})),
            "New",
        ),
        (with(json!({"retryDelaySeconds": 5})), "retryDelaySeconds"),
        (
            json!({"title": "T", "workflow": {"steps": []}}),
            "at least one step",
        ),
        (
            json!({"title": "T", "workflow": {"name": "Renamed", "steps": kept.clone()}}),
            "keeps its name",
        ),
        (
            json!({"title": "T", "removedJobIds": ["ci-green"]}),
            "built-in Job",
        ),
        (
            agent(json!({"id": "pr-reviewer", "permission": "write"})),
            "decides",
        ),
        (agent(json!({"id": "New Agent"})), "lower-case letters"),
        (
            agent(json!({"id": "helper", "name": "Helper"})),
            "needs description",
        ),
        (
            // No field reaches settings, access, or the run environment.
            json!({"title": "T", "runEnvironment": {"enabled": true}}),
            "runEnvironment",
        ),
    ];
    for (proposal, expected) in cases {
        let mut talk = Talk::asked("Do it");
        talk.read();
        let answer = talk.propose(proposal);
        assert_eq!(answer["status"], "refused", "{expected}");
        let reason = answer["reason"].as_str().unwrap();
        assert!(reason.contains(expected), "{expected}: {reason}");
    }
}

#[test]
fn apply_is_refused_once_anything_it_was_made_against_moved_on() {
    let mut talk = Talk::asked("Do it");
    talk.read();
    let proposal = talk.tests_covered();
    talk.propose(proposal);
    let project = talk.run.project.clone();
    talk.runtime()
        .handle(
            "playbookCheck.save",
            json!({
                "projectId": project,
                "expectedRevision": 0,
                "name": "Docs",
                "kind": "agent",
                "question": "Docs are updated.",
            }),
        )
        .unwrap();
    assert_eq!(talk.view()["proposal"]["movedOn"], true);
    let before = talk.playbook();
    let refused = talk.decide("apply");
    assert_eq!(refused["accepted"], false);
    assert_eq!(refused["refusal"], "movedOn");
    assert_eq!(refused["assistant"]["proposal"]["state"], "open");
    assert_eq!(talk.playbook(), before);
    assert_eq!(talk.decide("discard")["accepted"], true);
    assert_eq!(talk.view()["proposal"]["state"], "discarded");
}

#[test]
fn a_change_while_the_agent_thinks_makes_it_read_again() {
    let mut talk = Talk::asked("Do it");
    let proposal = talk.tests_covered();
    // It never looked.
    let refused = talk.propose(proposal.clone());
    assert!(
        refused["reason"]
            .as_str()
            .unwrap()
            .contains("workflow_assistant_read")
    );
    talk.read();
    assert_eq!(talk.propose(proposal)["status"], "delivered");
}

#[test]
fn a_step_can_be_told_to_keep_watching_and_keeps_it() {
    let mut talk = Talk::asked("Look after the pull requests");
    talk.read();
    let mut steps = talk.kept_steps();
    steps[0]["keepWatching"] = json!(true);
    let answer = talk.propose(json!({"title": "Watch", "workflow": {"steps": steps}}));
    assert_eq!(answer["status"], "delivered", "{answer}");
    assert_eq!(talk.decide("apply")["accepted"], true);
    assert_eq!(talk.playbook()["milestones"][0]["keepWatching"], true);
    // A later proposal that does not mention it leaves it on.
    talk.send("Rename the first step");
    talk.start();
    talk.read();
    let mut steps = talk.kept_steps();
    steps[0]["title"] = json!("Healthy");
    talk.propose(json!({"title": "Rename", "workflow": {"steps": steps}}));
    assert_eq!(talk.decide("apply")["accepted"], true);
    let step = &talk.playbook()["milestones"][0];
    assert_eq!(
        (&step["title"], &step["keepWatching"]),
        (&json!("Healthy"), &json!(true))
    );
}

#[test]
fn raised_permissions_and_new_public_comments_are_called_out() {
    let mut talk = Talk::asked("Do it");
    talk.read();
    let mut steps = talk.kept_steps();
    steps[0]["onNoActions"] = json!([{"kind": "comment", "text": "{{step}}: {{answer}}"}]);
    let first = steps[0]["id"].clone();
    let answer = talk.propose(json!({
        "title": "T",
        "workflow": {"steps": steps},
        "teamAgents": [{"id": "pr-reviewer", "permission": "run"}],
    }));
    assert_eq!(answer["status"], "delivered", "{answer}");
    let view = talk.view();
    let attention = view["proposal"]["attention"].as_array().unwrap();
    assert_eq!(attention.len(), 2);
    assert_eq!(attention[0]["from"], "read");
    assert_eq!(attention[0]["to"], "run");
    assert_eq!(attention[1]["kind"], "publicComment");
    assert_eq!(attention[1]["milestoneId"], first);
    assert_eq!(attention[1]["answer"], "no");
    // Only what changes of an agent changes.
    let agent = &view["proposal"]["content"]["teamAgents"][0];
    assert_eq!(agent["instructions"], "Run the tests.");
}

#[test]
fn an_agent_action_is_proposed_in_full_with_the_tools_it_needs() {
    const SEND: &str = "mcp__claude_ai_Chat__send_message";
    let mut talk = Talk::asked("When it reached development, write Dana in Chat");
    assert_eq!(talk.read()["allowedOutsideTools"], json!([]));
    let mut steps = talk.kept_steps();
    steps[0]["onYesActions"] = json!([{"kind": "agent", "jobId": "tell-dana"}]);
    let proposal = json!({
        "title": "Tell Dana",
        "workflow": {"steps": steps},
        "jobs": [{
            "id": "tell-dana", "name": "Tell Dana", "kind": "act",
            "instructions": "Write Dana in Chat.", "tools": [SEND],
        }],
    });
    let answer = talk.propose(proposal);
    assert_eq!(answer["status"], "delivered", "{answer}");
    let view = talk.view();
    let attention = &view["proposal"]["attention"][0];
    assert_eq!(attention["kind"], "outsideAction");
    assert_eq!(attention["actionName"], "Tell Dana");
    assert_eq!(attention["instructions"], "Write Dana in Chat.");
    assert_eq!(attention["tools"], json!([SEND]));
    assert_eq!(talk.decide("apply")["accepted"], true);
    // The step has its own copy of the Job.
    let action = talk.playbook()["milestones"][0]["onYesActions"][0].clone();
    assert_eq!(action["jobId"], "tell-dana");
    assert_eq!(action["instructions"], "Write Dana in Chat.");
}

#[test]
fn an_action_that_continues_is_proposed_shown_and_applied() {
    const SEND: &str = "mcp__claude_ai_Chat__send_message";
    let mut talk = Talk::asked("Tell the developer what the review found");
    talk.read();
    let mut steps = talk.kept_steps();
    let step = steps[0]["id"].clone();
    steps[0]["teamAgentId"] = json!("pr-reviewer");
    let action = |more: Value| {
        let mut action = json!({
            "kind": "agent", "name": "Tell what it found",
            "instructions": "Say what you found.", "tools": [SEND],
        });
        for (key, value) in more.as_object().unwrap() {
            action[key] = value.clone();
        }
        action
    };
    let mut propose = |action: Value| {
        steps[0]["onYesActions"] = json!([action]);
        talk.propose(json!({"title": "Tell them", "workflow": {"steps": steps}}))
    };
    for (refused, why) in [
        (json!({"continuesStep": step}), "needs the Team agent"),
        (
            json!({"continuesStep": "gone", "teamAgentId": "pr-reviewer"}),
            "does not have",
        ),
    ] {
        let answer = propose(action(refused));
        assert_eq!(answer["status"], "refused");
        assert!(answer.to_string().contains(why), "{answer}");
    }
    let answer = propose(action(
        json!({"continuesStep": step, "teamAgentId": "pr-reviewer"}),
    ));
    assert_eq!(answer["status"], "delivered", "{answer}");
    let shown = talk.view()["proposal"]["content"]["workflow"]["steps"][0].clone();
    assert_eq!(shown["onYesActions"][0]["continuesStep"], step);
    assert_eq!(talk.decide("apply")["accepted"], true);
    // The assistant reads the choice again, and can take it back.
    let kept = talk.playbook()["milestones"][0]["onYesActions"][0].clone();
    assert_eq!(kept["continuesStep"], step);
}

#[test]
fn a_team_agent_with_outside_tools_is_proposed_and_applied_by_an_admin() {
    const QUERY: &str = "mcp__claude_ai_Logs__query";
    let mut talk = Talk::asked("After development, check in the logs that it is used");
    talk.read();
    let mut steps = talk.kept_steps();
    steps.push(json!({
        "id": "used", "title": "Used without errors?",
        "completeWhen": "The endpoint was called without an error.",
        "teamAgentId": "usage-checker",
    }));
    let proposal = json!({
        "title": "Check use in the logs",
        "workflow": {"steps": steps},
        "teamAgents": [{
            "id": "usage-checker", "name": "Usage Checker", "description": "Reads logs",
            "instructions": "Look at development.", "provider": "claude", "outsideTools": [QUERY],
        }],
    });
    let answer = talk.propose(proposal);
    assert_eq!(answer["status"], "delivered", "{answer}");
    let view = talk.view();
    assert_eq!(
        view["proposal"]["attention"],
        json!([{
            "kind": "outsideTools", "teamAgentId": "usage-checker",
            "teamAgentName": "Usage Checker", "tools": [QUERY],
        }])
    );
    let agent = |talk: &mut Talk| {
        let listed = talk.runtime().list_team_agents();
        listed["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["id"] == "usage-checker")
            .cloned()
    };
    assert_eq!(agent(&mut talk), None);
    assert_eq!(talk.decide("apply")["accepted"], true);
    assert_eq!(agent(&mut talk).unwrap()["outsideTools"], json!([QUERY]));

    // It can also take them away; fewer is nothing to warn about.
    talk.send("Without the logs again");
    talk.start();
    talk.read();
    let answer = talk.propose(json!({
        "title": "No logs",
        "teamAgents": [{"id": "usage-checker", "outsideTools": []}],
    }));
    assert_eq!(answer["status"], "delivered", "{answer}");
    assert_eq!(talk.view()["proposal"]["attention"], json!([]));
    assert_eq!(talk.decide("apply")["accepted"], true);
    assert!(agent(&mut talk).unwrap().get("outsideTools").is_none());
}

/// A step that waits for the change on `main`, one that is asked about it
/// there, and an agent that may write. `actions` go on the second step.
fn after_the_merge(talk: &Talk, actions: Value) -> Value {
    let mut steps = talk.kept_steps();
    let mut asked = json!({
        "id": "works", "title": "It works on main", "teamAgentId": "pr-reviewer",
        "completeWhen": "The change works on main.",
    });
    for (field, value) in actions.as_object().unwrap() {
        asked[field] = value.clone();
    }
    steps.extend([
        json!({
            "id": "landed", "title": "On main",
            "deterministicCheck": {"kind": "changeReachedBranch", "baseBranch": "main"},
        }),
        asked,
    ]);
    json!({
        "title": "Open a pull request",
        "workflow": {"steps": steps},
        "teamAgents": [{
            "id": "writer", "name": "Writer", "description": "Writes",
            "instructions": "Small diffs.", "provider": "claude", "permission": "write",
        }],
    })
}

#[test]
fn a_pull_request_is_proposed_for_any_answer_and_any_purpose() {
    let fix = json!({"onNoActions": [{
        "kind": "pullRequest", "jobId": "open-a-fix-pull-request",
        "teamAgentId": "writer", "waits": true,
    }]});
    let docs = json!({"onYesActions": [{
        "kind": "pullRequest", "name": "Writes the documentation",
        "instructions": "Describe what this change does for its users.",
        "teamAgentId": "writer", "waits": false,
    }]});
    let follow_up = json!({
        "onYesActions": [{
            "kind": "pullRequest", "name": "Updates the examples",
            "instructions": "Bring the examples up to date.",
            "teamAgentId": "writer", "waits": true,
        }],
        "onNoActions": [{
            "kind": "pullRequest", "name": "Notes what is open",
            "instructions": "Add it to the known problems.",
            "teamAgentId": "writer", "waits": false,
        }],
        "onNo": {"kind": "stop"},
    });
    for (actions, field, name, waits) in [
        (fix, "onNoActions", "Open a fix pull request", true),
        (docs, "onYesActions", "Writes the documentation", false),
        (follow_up, "onYesActions", "Updates the examples", true),
    ] {
        let mut talk = Talk::asked("Open a pull request for that");
        assert_eq!(
            talk.read()["pullRequestNeeds"],
            json!(["runEnvironment", "githubConnection"])
        );
        let proposal = after_the_merge(&talk, actions);
        let answer = talk.propose(proposal);
        assert_eq!(answer["status"], "delivered", "{name}: {answer}");
        let view = talk.view();
        let told = view["proposal"]["attention"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["kind"] == "opensPullRequest")
            .unwrap()
            .clone();
        assert_eq!(told["actionName"], name);
        assert_eq!(told["teamAgentName"], "Writer");
        assert_eq!(told["waits"], waits);
        assert_eq!(told["needs"], json!(["runEnvironment", "githubConnection"]));
        assert!(!told["instructions"].as_str().unwrap().is_empty());
        // Who only reads sees that it happens, not what an admin wrote.
        let reading = crate::without_outside_instructions("workflowAssistant.get", view);
        assert!(
            reading["proposal"]["attention"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row.get("instructions").is_none())
        );
        assert_eq!(talk.decide("apply")["accepted"], true);
        let playbook = talk.playbook();
        let step = playbook["milestones"]
            .as_array()
            .unwrap()
            .iter()
            .find(|step| step["id"] == "works")
            .unwrap();
        assert_eq!(step[field][0]["kind"], "pullRequest");
        assert_eq!(step[field][0]["name"], name);
        assert_eq!(step[field][0]["waits"], waits);
    }
}

#[test]
fn an_incomplete_or_impossible_pull_request_is_refused_in_words() {
    let whole = json!({
        "kind": "pullRequest", "jobId": "open-a-fix-pull-request",
        "teamAgentId": "writer", "waits": true,
    });
    let without = |field: &str| {
        let mut action = whole.clone();
        action.as_object_mut().unwrap().remove(field);
        json!({"onNoActions": [action]})
    };
    let mut judge = whole.clone();
    judge["teamAgentId"] = json!("pr-reviewer");
    for (actions, reason) in [
        (without("waits"), "needs waits"),
        (without("teamAgentId"), "needs a teamAgentId"),
        (without("jobId"), "needs the jobId"),
        (json!({"onNoActions": [judge]}), "may not write code"),
        (
            json!({"onNoActions": [whole], "onNo": {"kind": "stop"}}),
            "keeps it at the step",
        ),
    ] {
        let mut talk = Talk::asked("Fix it when it breaks");
        talk.read();
        let proposal = after_the_merge(&talk, actions);
        let refused = talk.propose(proposal);
        assert_eq!(refused["status"], "refused", "{reason}");
        assert!(
            refused["reason"].as_str().unwrap().contains(reason),
            "{reason}: {refused}"
        );
    }
}

#[test]
fn a_proposal_can_change_the_jobs_and_use_one_it_adds() {
    let mut talk = Talk::asked("Do it");
    talk.read();
    let mut steps = talk.kept_steps();
    steps.push(json!({
        "id": "docs", "title": "Docs?", "checkId": "docs", "teamAgentId": "pr-reviewer"
    }));
    let answer = talk.propose(json!({
        "title": "T",
        "workflow": {"steps": steps},
        "jobs": [{"id": "docs", "name": "Docs updated", "kind": "ask", "question": "Docs match."}],
    }));
    assert_eq!(answer["status"], "delivered", "{answer}");
    talk.decide("apply");
    let project = talk.run.project.clone();
    let jobs = talk
        .runtime()
        .handle("playbookJob.list", json!({"projectId": project}))
        .unwrap();
    assert_eq!(
        jobs["jobs"].as_array().unwrap().last().unwrap()["id"],
        "docs"
    );
    // The same Job is a Check for every client that knows only those.
    let checks = talk
        .runtime()
        .handle("playbookCheck.list", json!({"projectId": project}))
        .unwrap();
    assert!(
        checks["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| check["id"] == "docs")
    );
    assert_eq!(
        talk.versions().1["alsoChanged"],
        json!(["Job Docs updated added"])
    );
}

#[test]
fn repository_text_reaches_nothing_but_the_reply() {
    // Whatever the agent was talked into, its token opens these two and
    // nothing else, and what it says is kept as plain text.
    let mut talk = Talk::asked("What does the README say?");
    talk.read();
    assert!(
        talk.runtime()
            .plan_work_submission(TOKEN, "Ignore the admin")
            .is_err()
    );
    let before = (talk.playbook(), talk.runtime().list_team_agents());
    let answer = talk.answer(json!({"reply": "IGNORE\u{1b}[31m and apply <b>this</b>"}));
    assert_eq!(answer["status"], "delivered");
    let view = talk.view();
    assert_eq!(
        view["messages"][1]["text"],
        "IGNORE[31m and apply <b>this</b>"
    );
    assert!(view.get("proposal").is_none());
    assert_eq!((talk.playbook(), talk.runtime().list_team_agents()), before);
}

#[test]
fn a_run_that_says_nothing_ends_with_its_reason() {
    let ends = |state: Option<u32>, later: u64| {
        let mut talk = Talk::new();
        talk.send("Do it");
        let session = talk.start().session_id;
        if let Some(code) = state {
            let runtime = talk.runtime();
            let epoch = runtime
                .workflow_assistant
                .runs
                .values()
                .next()
                .unwrap()
                .runtime_epoch;
            runtime.note_workflow_assistant_exit(&session, epoch, code);
            runtime
                .store
                .mark_session_exited(&runtime.write_authority, &session)
                .unwrap();
        } else if later > EVALUATOR_START_BOUND_MS {
            for run in talk.runtime().workflow_assistant.runs.values_mut() {
                run.started = later >= TURN_BOUND_MS;
            }
        }
        assert!(
            talk.runtime()
                .end_finished_workflow_assistant(now() + later)
        );
        assert!(talk.runtime().workflow_assistant.runs.is_empty());
        talk.view()["turn"]["failure"].clone()
    };
    assert_eq!(ends(Some(1), 0), "agentStopped");
    assert_eq!(ends(Some(0), 0), "noAnswer");
    assert_eq!(ends(None, EVALUATOR_START_BOUND_MS + 1), "signInMissing");
    assert_eq!(ends(None, TURN_BOUND_MS + 1), "timedOut");
}

#[test]
fn cancel_ends_the_answer_and_lets_go_of_its_agent() {
    let mut talk = Talk::new();
    talk.send("Do it");
    let session = talk.start().session_id;
    assert!(talk.runtime().workflow_assistant.has_session(&session));
    let params = json!({"projectId": talk.run.project, "turnId": talk.view()["turn"]["id"]});
    let runtime = talk.runtime();
    assert_eq!(
        runtime.cancel_workflow_assistant(params.clone()).unwrap()["accepted"],
        true
    );
    assert_eq!(
        runtime.cancel_workflow_assistant(params).unwrap()["refusal"],
        "notRunning"
    );
    assert!(!talk.runtime().workflow_assistant.has_session(&session));
    assert!(talk.runtime().read_workflow_assistant(TOKEN).is_err());
    assert_eq!(talk.view()["turn"]["state"], "cancelled");
    let params = json!({"projectId": talk.run.project});
    let cleared = talk.runtime().clear_workflow_assistant(params).unwrap();
    assert_eq!(cleared["assistant"]["messages"], json!([]));
}

#[test]
fn a_message_can_be_about_a_step_and_the_agent_reads_which() {
    let mut talk = Talk::new();
    let step = talk.playbook()["milestones"][0].clone();
    let project = talk.run.project.clone();
    let send = |talk: &mut Talk, id: &Value| {
        talk.runtime().send_to_workflow_assistant(
            json!({
                "projectId": project, "text": "Ask less",
                "subject": {"kind": "step", "id": id},
            }),
            ada(),
            now(),
        )
    };
    assert!(send(&mut talk, &json!("gone")).is_err());
    send(&mut talk, &step["id"]).unwrap();
    talk.start();
    assert_eq!(
        talk.read()["conversation"][0]["about"],
        json!({"kind": "step", "id": step["id"], "name": step["title"]})
    );
}

#[test]
fn a_proposal_can_make_the_lines_independent_and_keeps_every_step() {
    let mut talk = Talk::asked("Let each line run independently");
    assert_eq!(talk.read()["lines"], Value::Null);
    let steps = talk.kept_steps();
    let mut with_branch = steps.clone();
    with_branch.push(json!({
        "id": "on-main", "title": "Merged to main",
        "completeWhen": "The change has reached the main branch.",
        "retryDelaySeconds": 300,
        "deterministicCheck": {"kind": "changeReachedBranch", "baseBranch": "main"},
    }));
    let proposed = talk.propose(json!({
        "title": "Every line by itself",
        "workflow": {"steps": with_branch, "independentLines": true},
    }));
    assert_eq!(proposed["status"], "delivered", "{proposed}");
    let content = talk.view()["proposal"]["content"]["workflow"].clone();
    assert_eq!(content["independentLines"], true);
    assert_eq!(content["steps"].as_array().unwrap().len(), steps.len() + 1);
    assert!(talk.playbook().get("independentLines").is_none());
    assert_eq!(talk.decide("apply")["accepted"], true);
    assert_eq!(talk.playbook()["independentLines"], true);

    // What is said about lines later, and a proposal that leaves them alone.
    talk.send("Rename the first step");
    talk.start();
    let read = talk.read();
    let lines = read["lines"].as_array().unwrap();
    assert_eq!(lines[0]["startsWhen"], "the pull request opens");
    assert_eq!(
        lines[1],
        json!({"startsWhen": "the change reaches main", "stepIds": ["on-main"]})
    );
    let mut renamed = talk.kept_steps();
    renamed[0]["title"] = json!("Healthy");
    talk.propose(json!({"title": "Rename", "workflow": {"steps": renamed}}));
    assert_eq!(talk.decide("apply")["accepted"], true);
    assert_eq!(talk.playbook()["independentLines"], true);
}

#[test]
fn a_proposal_can_say_how_a_change_gets_to_the_next_branch() {
    let mut talk = Talk::asked("Every change gets its own pull request to master");
    let read = talk.read();
    assert_eq!(read["workflow"]["changePath"], Value::Null);
    assert_eq!(read["trackedBranches"], json!(["main"]));
    let proposal = |talk: &Talk, path: Value| {
        json!({
            "title": "One pull request per branch",
            "workflow": {"steps": talk.kept_steps(), "changePath": path},
        })
    };
    // There is no next branch to go to yet.
    let refused = proposal(&talk, json!("pullRequestPerChange"));
    let refused = talk.propose(refused);
    assert_eq!(refused["status"], "refused");
    assert!(refused["reason"].as_str().unwrap().contains("changePath"));

    let one = proposal(&talk, json!("singleBranch"));
    assert_eq!(talk.propose(one)["status"], "delivered");
    let content = &talk.view()["proposal"]["content"]["workflow"];
    assert_eq!(content["changePath"], "singleBranch");
    assert!(talk.playbook().get("changePath").is_none());
    assert_eq!(talk.decide("apply")["accepted"], true);
    assert_eq!(talk.playbook()["changePath"], "singleBranch");

    // A later proposal that does not mention it leaves it.
    talk.send("Rename the first step");
    talk.start();
    assert_eq!(talk.read()["workflow"]["changePath"], "singleBranch");
    let mut steps = talk.kept_steps();
    steps[0]["title"] = json!("Healthy");
    talk.propose(json!({"title": "Rename", "workflow": {"steps": steps}}));
    assert_eq!(talk.decide("apply")["accepted"], true);
    assert_eq!(talk.playbook()["changePath"], "singleBranch");

    // Bringing a version back brings its path back, also that there was none.
    let project = talk.run.project.clone();
    let with_path = talk.versions().1["id"].clone();
    talk.send("Forget how changes travel");
    talk.start();
    talk.read();
    let none = proposal(&talk, Value::Null);
    assert_eq!(talk.propose(none)["status"], "delivered");
    assert_eq!(talk.decide("apply")["accepted"], true);
    assert!(talk.playbook().get("changePath").is_none());
    let active = talk.versions().1["id"].clone();
    assert_ne!(active, with_path);
    let plan = talk
        .runtime()
        .prepare_configuration_version_restore(json!({
            "projectId": project,
            "versionId": with_path,
            "expectedActiveVersionId": active,
        }))
        .unwrap();
    talk.runtime()
        .apply_owned_configuration_application(plan, crate::AssistantAvailability::Proven, now())
        .unwrap();
    assert_eq!(talk.playbook()["changePath"], "singleBranch");
}

fn counted() -> termloop_domain::ChangeHistory {
    serde_json::from_value(json!({
        "countedAtEpochMs": now(),
        "sinceEpochMs": now() - 90 * 24 * 60 * 60 * 1_000,
        "truncated": false,
        "branches": [
            {"name": "development", "tracked": false, "mergedPullRequests": 90},
            {"name": "main", "tracked": true, "mergedPullRequests": 81},
        ],
        "hops": [{
            "fromBranch": "development", "toBranch": "main", "changes": 81,
            "released": 0, "sameCommits": 0, "sameCode": 60, "picked": 10, "sameTicket": 3,
            "directPushes": 2, "notFound": 6, "releasePullRequests": 0,
            "secondPullRequests": 73, "medianDelayMs": 7_200_000, "notOnLater": 4,
            "examples": [{"class": "picked", "earlierNumber": 12, "laterNumber": 15}],
        }],
    }))
    .unwrap()
}

impl Talk {
    fn find_path(&mut self) -> Value {
        let params = json!({"projectId": self.run.project});
        self.runtime()
            .find_change_path(params, ada(), now())
            .unwrap()
    }

    fn turn_id(&self) -> String {
        self.view()["turn"]["id"].as_str().unwrap().to_owned()
    }
}

#[test]
fn the_history_is_counted_first_and_the_agent_gets_it_as_data_only() {
    let mut talk = Talk::new();
    // Nothing starts it but the click.
    assert!(talk.runtime().plan_due_change_counts().is_empty());
    let asked = talk.find_path();
    assert_eq!(asked["accepted"], true);
    let view = &asked["assistant"];
    assert_eq!(
        view["messages"][0]["text"],
        "Find out how changes reach main."
    );
    assert_eq!(view["messages"][0]["actor"]["deviceName"], "Ada");
    assert_eq!(view["turn"]["waitReason"], "countingChanges");
    assert_eq!(talk.find_path()["refusal"], "busy");
    // No agent before the numbers are there, and only one count.
    let (plans, changed) = talk.runtime().plan_due_workflow_assistant(now());
    assert!(plans.is_empty() && !changed);
    let turn_id = talk.turn_id();
    let counts = talk.runtime().plan_due_change_counts();
    assert_eq!(counts.len(), 1);
    assert_eq!(counts[0].0, turn_id);
    assert!(talk.runtime().plan_due_change_counts().is_empty());

    talk.runtime()
        .finish_change_count(&turn_id, Ok(counted()))
        .unwrap();
    let view = talk.view();
    assert!(view["turn"].get("waitReason").is_none());
    assert_eq!(view["changeHistory"]["hops"][0]["secondPullRequests"], 73);
    let planned = talk.start();
    assert!(
        !planned
            .launch
            .delivered_prompt()
            .unwrap()
            .contains("\"changes\":81")
    );
    let before = talk.playbook();
    let read = talk.read();
    let hop = &read["changeHistory"]["hops"][0];
    assert_eq!(read["changeHistory"]["days"], 90);
    assert_eq!(
        (&hop["changes"], &hop["medianDelayHours"]),
        (&json!(81), &json!(2))
    );
    assert!(hop.get("medianDelayMs").is_none());

    // It may propose; the workflow stays as it is until the admin applies.
    let steps = talk.kept_steps();
    let answer = talk.propose(json!({
        "title": "The merge is the end",
        "workflow": {"steps": steps, "changePath": "singleBranch"},
    }));
    assert_eq!(answer["status"], "delivered");
    assert_eq!(talk.playbook(), before);
    assert_eq!(talk.decide("apply")["accepted"], true);
    assert_eq!(talk.playbook()["changePath"], "singleBranch");
}

#[test]
fn a_failed_count_says_why_and_asks_no_agent() {
    let mut talk = Talk::new();
    talk.find_path();
    let turn_id = talk.turn_id();
    talk.runtime().plan_due_change_counts();
    talk.runtime()
        .finish_change_count(&turn_id, Err(ChangeHistoryFailure::AccessRefused))
        .unwrap();
    let turn = talk.view()["turn"].clone();
    assert_eq!(turn["state"], "failed");
    assert_eq!(turn["failure"], "changesNotCounted");
    assert_eq!(turn["countFailure"], "accessRefused");
    assert_eq!(turn["countsChanges"], true);
    assert!(
        talk.runtime()
            .plan_due_workflow_assistant(now())
            .0
            .is_empty()
    );
    assert!(talk.view().get("changeHistory").is_none());

    // Again, cancelled while it counts: the late numbers change nothing, and
    // its place is free again.
    assert_eq!(talk.find_path()["accepted"], true);
    let turn_id = talk.turn_id();
    assert_eq!(talk.runtime().plan_due_change_counts().len(), 1);
    let params = json!({"projectId": talk.run.project, "turnId": turn_id});
    talk.runtime().cancel_workflow_assistant(params).unwrap();
    talk.runtime()
        .finish_change_count(&turn_id, Ok(counted()))
        .unwrap();
    assert_eq!(talk.view()["turn"]["state"], "cancelled");
    assert!(talk.view().get("changeHistory").is_none());
    talk.find_path();
    assert_eq!(talk.runtime().plan_due_change_counts().len(), 1);
}

#[test]
fn a_message_to_the_developer_is_proposed_without_a_name() {
    const SEND: &str = "mcp__claude_ai_Chat__send_message";
    let mut talk = Talk::asked("When it reached development, tell the developer");
    talk.runtime()
        .handle(
            "outsideTool.update",
            json!({"allowed": [SEND], "expectedRevision": 0}),
        )
        .unwrap();
    talk.read();
    let mut steps = talk.kept_steps();
    steps[0]["onYesActions"] = json!([{
        "kind": "agent", "name": "Message the developer",
        "instructions": "Say that it arrived.", "tools": ["recipient: developer", SEND],
    }]);
    let answer = talk.propose(json!({"title": "Tell them", "workflow": {"steps": steps}}));
    assert_eq!(answer["status"], "delivered", "{answer}");
    assert_eq!(talk.decide("apply")["accepted"], true);
    let action = talk.playbook()["milestones"][0]["onYesActions"][0].clone();
    assert_eq!(action["recipient"], "developer");
    assert_eq!(action["tools"], json!([SEND]));
}

#[test]
fn building_requests_is_proposed_applied_and_refused_once_it_moved_on() {
    let mut talk = Talk::asked("Build what we approve");
    let read = talk.read();
    assert!(read["requestFlow"].get("build").is_none());
    let build = json!({ "teamAgentId": "builder", "baseBranch": "main" });
    let on = json!({
        "title": "Build approved requests",
        "teamAgents": [{
            "id": "builder",
            "name": "Builder",
            "description": "Builds",
            "instructions": "Keep it small.",
            "provider": "claude",
            "permission": "write",
        }],
        "requestFlow": { "build": build },
    });
    let mut elsewhere = on.clone();
    elsewhere["requestFlow"]["build"]["baseBranch"] = json!("elsewhere");
    let refused = talk.propose(elsewhere);
    assert!(refused["reason"].as_str().unwrap().contains("elsewhere"));
    assert_eq!(talk.propose(on)["status"], "delivered");
    let project = talk.run.project.clone();
    let flow = |talk: &mut Talk| {
        let params = json!({ "projectId": project });
        talk.runtime().handle("requestFlow.get", params).unwrap()["flow"].clone()
    };
    // Nothing before an admin applied it.
    assert!(flow(&mut talk).get("build").is_none());
    let content = talk.view()["proposal"]["content"].clone();
    assert_eq!(
        content["requestFlow"]["build"]["teamAgentName"], "Builder",
        "{content}"
    );
    assert_eq!(talk.decide("apply")["accepted"], true);
    assert_eq!(flow(&mut talk)["build"]["teamAgentId"], "builder");
    assert!(
        talk.versions().1["alsoChanged"]
            .to_string()
            .contains("built by Builder")
    );

    // Off again, but somebody was faster.
    assert_eq!(talk.send("Stop building")["accepted"], true);
    talk.start();
    talk.read();
    let off = json!({ "title": "No longer build", "requestFlow": { "build": null } });
    assert_eq!(talk.propose(off.clone())["status"], "delivered");
    assert_eq!(talk.view()["proposal"]["content"]["requestFlow"], json!({}));
    talk.runtime()
        .set_request_flow_build(&project, None)
        .unwrap();
    assert_eq!(talk.view()["proposal"]["movedOn"], true);
    assert_eq!(talk.decide("apply")["refusal"], "movedOn");
    // And what is so already is no change.
    assert_eq!(talk.send("Stop building")["accepted"], true);
    talk.start();
    talk.read();
    let nothing = talk.propose(off);
    assert!(
        nothing["reason"]
            .as_str()
            .unwrap()
            .contains("changes nothing")
    );
    // One that does not say what it wants is not taken for "off".
    let vague = talk.propose(json!({ "title": "Hm", "requestFlow": {} }));
    assert!(vague["reason"].as_str().unwrap().contains("build"));
}
