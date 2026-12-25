use termloop_domain::{PlaybookActionRun, PlaybookStepConversation, TaskLanding};
use termloop_store::{PullRequestLandingUpdate, Store};

use super::*;
use crate::companion_integrations::playbook_deterministic::DeterministicStepOutcome;

const REVIEWER: &str = "pr-reviewer";
const DAY: u64 = 24 * HOUR;

fn now() -> u64 {
    termloop_platform::current_epoch_ms()
}

/// The value after `flag`.
fn after(launch: &termloop_invocation::LaunchPayload, flag: &str) -> Option<String> {
    let args = launch.args();
    let at = args.iter().position(|argument| argument == flag)?;
    args.get(at + 1).cloned()
}

fn is_copy(planned: &PlannedEvaluator) -> bool {
    let args = planned.launch.args();
    args.iter().any(|argument| argument == "--fork-session")
}

impl Fixture {
    /// The step's action goes on with the step it follows.
    fn continuing() -> Self {
        let mut fixture = Self::new();
        fixture.change_step(|step| {
            let PlaybookStepAction::Agent(action) = &mut step.on_yes_actions[0] else {
                panic!("the step's agent action");
            };
            action.team_agent_id = Some(REVIEWER.into());
            action.continues_step = Some(step.id.clone());
        });
        fixture
    }

    /// The step's own agent answers it, and its process ends.
    fn review(&mut self, check: &str, verdict: PlaybookStepVerdict) -> PlannedEvaluator {
        let claim = self.run.claim(check);
        let planned = self.run.plan(&claim);
        self.run.answer(&planned.session_id, check, verdict);
        self.agent_ends(&planned.session_id);
        planned
    }

    fn known(&self) -> &[PlaybookStepConversation] {
        self.run.runtime.store.playbook_step_conversations()
    }

    fn restart(&mut self) {
        let root = self.run.root.clone();
        let runtime = self.runtime();
        runtime.store = Store::open(root.join("state.json")).unwrap();
        runtime
            .store
            .settle_outside_actions_on_restart(&runtime.write_authority, now())
            .unwrap();
        runtime.outside_actions = Default::default();
        runtime.playbook_evaluation.evaluations.clear();
    }

    fn edit_agent(&mut self, instructions: &str) {
        let library = self.runtime().handle("teamAgent.list", json!({})).unwrap();
        self.runtime()
            .handle(
                "teamAgent.update",
                json!({
                    "id": REVIEWER,
                    "name": "Reviewer",
                    "description": "Reviews",
                    "instructions": instructions,
                    "provider": "claude",
                    "permission": "read",
                    "expectedRevision": library["revision"],
                }),
            )
            .unwrap();
    }

    fn change_known(&mut self, change: impl Fn(&mut PlaybookStepConversation)) {
        let mut known = self.known()[0].clone();
        change(&mut known);
        let runtime = self.runtime();
        runtime
            .store
            .keep_playbook_step_conversation(&runtime.write_authority, known)
            .unwrap();
    }

    fn starts_fresh(&mut self, why: &str) {
        let (_, plan) = self.plan(now());
        let planned = planned_evaluator(&plan);
        assert!(!is_copy(&planned));
        assert_eq!(after(&planned.launch, "--resume"), None);
        let prompt = planned.launch.delivered_prompt().unwrap();
        assert!(!prompt.contains("This conversation goes on"));
        let view = self.view();
        let note = view["note"].as_str().unwrap();
        assert!(
            note.starts_with("Started fresh: ") && note.contains(why),
            "{note}"
        );
    }
}

#[test]
fn an_action_goes_on_with_the_review_but_has_only_its_own_tools() {
    let mut fixture = Fixture::continuing();
    let review = fixture.review("check-1", PlaybookStepVerdict::Passed);
    let known = fixture.known()[0].resume_ref.native_session_id.clone();

    let (_, planned) = fixture.start(now());
    assert!(is_copy(&planned));
    assert_eq!(after(&planned.launch, "--resume"), Some(known.clone()));
    assert_ne!(planned.session_id, review.session_id);
    assert_eq!(after(&planned.launch, "--tools").unwrap(), "ToolSearch");
    assert_eq!(
        after(&planned.launch, "--allowedTools").unwrap(),
        format!("ToolSearch,mcp__termloop_next__outside_action_report,{SEND}")
    );
    let args = planned.launch.args().join(" ");
    for flag in ["--restricted", "--setting-sources=", "dontAsk"] {
        assert!(args.contains(flag), "{flag}");
    }
    assert!(after(&review.launch, "--tools").unwrap().contains("Read"));
    let prompt = planned.launch.delivered_prompt().unwrap();
    assert!(prompt.contains("This conversation goes on"));
    assert!(prompt.contains(r#""changedSince":false"#) && prompt.contains("Write Dana."));

    // Nothing a client or the agent reads names the conversation.
    let project = fixture.run.project.clone();
    let runtime = fixture.runtime();
    let told = [
        runtime
            .playbook_runtime(json!({"projectId": project}))
            .unwrap(),
        runtime
            .playbook_evaluation_history(json!({"projectId": project}))
            .unwrap(),
        json!(prompt),
    ]
    .map(|told| told.to_string())
    .join("");
    assert!(!told.contains(&known) && fixture.view()["note"].is_null());
}

#[test]
fn an_action_without_the_option_stays_fresh() {
    let mut fixture = Fixture::continuing();
    fixture.change_action(|action| action.continues_step = None);
    fixture.review("check-1", PlaybookStepVerdict::Passed);
    let (_, planned) = fixture.start(now());
    assert!(!is_copy(&planned) && fixture.view()["note"].is_null());
}

#[test]
fn it_starts_fresh_and_says_why_when_it_cannot_go_on() {
    const NOT_IT: &str = "did not answer the step";
    type Change = fn(&mut Fixture);
    let cases: [(Change, &str); 7] = [
        (
            |fixture| fixture.edit_agent("Look elsewhere."),
            "instructions changed",
        ),
        (
            |fixture| fixture.change_known(|known| known.account_id = Some("another".into())),
            "another provider account",
        ),
        (
            |fixture| fixture.change_known(|known| known.head_commit = Some(HEAD_B.into())),
            NOT_IT,
        ),
        (
            |fixture| fixture.change_known(|known| known.entry += 1),
            NOT_IT,
        ),
        (
            |fixture| {
                fixture.change_known(|known| known.answer = termloop_domain::PlaybookStepAnswer::No)
            },
            NOT_IT,
        ),
        // The agent of the step is another one now.
        (
            |fixture| {
                fixture.change_action(|action| {
                    action.team_agent_id = Some("environment-verifier".into())
                })
            },
            NOT_IT,
        ),
        (
            |fixture| fixture.change_action(|action| action.team_agent_id = None),
            NOT_IT,
        ),
    ];
    for (change, why) in cases {
        let mut fixture = Fixture::continuing();
        fixture.review("check-1", PlaybookStepVerdict::Passed);
        change(&mut fixture);
        fixture.starts_fresh(why);
    }
}

#[test]
fn an_answer_the_agent_did_not_give_is_not_its_conversation() {
    // It said "not yet", which is no answer to go on from.
    let mut fixture = Fixture::continuing();
    fixture.review("check-1", PlaybookStepVerdict::Waiting);
    assert!(fixture.known().is_empty());

    // Even with a conversation about that very commit, a person's yes is not
    // the agent's.
    let mut answered = Fixture::continuing();
    answered.review("check-1", PlaybookStepVerdict::Passed);
    let mut known = answered.known()[0].clone();
    known.project_id = fixture.run.project.clone();
    let runtime = fixture.runtime();
    runtime
        .store
        .keep_playbook_step_conversation(&runtime.write_authority, known)
        .unwrap();
    let project = fixture.run.project.clone();
    let runtime = fixture.runtime();
    let answer = runtime.store.playbook_step_progress()[0].clone();
    let mut by_person = answer.clone();
    by_person.verdict = PlaybookStepVerdict::Passed;
    by_person.next_attempt_at_epoch_ms = None;
    by_person.answered_for = None;
    by_person.evaluator = termloop_domain::PlaybookStepEvaluator::User;
    by_person.hand_decision = Some(termloop_domain::PlaybookHandDecision::local());
    let runs = runtime.planned_actions(&project, &by_person, false, now());
    assert_eq!(runs.len(), 1);
    assert!(!runs[0].answered_by_agent);
    assert!(matches!(
        runtime.conversation_for(&runs[0]),
        Some(Err(why)) if why.contains("did not answer")
    ));
    let by_agent = PlaybookActionRun {
        answered_by_agent: true,
        ..runs[0].clone()
    };
    assert!(matches!(runtime.conversation_for(&by_agent), Some(Ok(_))));
}

#[test]
fn it_waits_until_the_review_stopped_writing() {
    let mut fixture = Fixture::continuing();
    let claim = fixture.run.claim("check-1");
    let review = fixture.run.plan(&claim);
    fixture
        .run
        .answer(&review.session_id, "check-1", PlaybookStepVerdict::Passed);
    // The Session as its launch records it.
    let known = fixture.known()[0].resume_ref.clone();
    let runtime = fixture.runtime();
    runtime
        .store
        .establish_session_resume_ref(&runtime.write_authority, &review.session_id, known)
        .unwrap();
    assert!(fixture.runtime().waits_for_an_ending_evaluator());
    assert!(fixture.nothing_starts(now()));
    fixture.agent_ends(&review.session_id);
    assert!(!fixture.runtime().waits_for_an_ending_evaluator());
    assert!(is_copy(&fixture.start(now()).1));
}

#[test]
fn a_lost_conversation_is_let_go_before_anything_starts() {
    let mut fixture = Fixture::continuing();
    let review = fixture.review("check-1", PlaybookStepVerdict::Passed);
    let (run_id, mut plan) = fixture.plan(now());
    // No provider ever wrote this one.
    assert!(plan.let_go_of_lost_conversation());
    fixture.runtime().note_lost_step_conversation(&run_id);
    assert!(!plan.let_go_of_lost_conversation());
    let planned = planned_evaluator(&plan);
    assert!(!is_copy(&planned));
    let prompt = planned.launch.delivered_prompt().unwrap();
    assert!(!prompt.contains("This conversation goes on") && prompt.contains("Write Dana."));
    let note = fixture.view()["note"].as_str().unwrap().to_owned();
    assert!(note.contains("no longer has the conversation"));
    assert_ne!(planned.session_id, review.session_id);
    // It stands beside what the agent reports.
    fixture.run.register_as(
        &planned.session_id,
        AgentMcpRole::OutsideAction {
            run_id: run_id.clone(),
        },
        TOKEN,
    );
    fixture
        .runtime()
        .outside_actions
        .note_started(&run_id, &planned.session_id);
    fixture
        .report(json!({"outcome": "done", "message": "Wrote Dana."}), now())
        .unwrap();
    assert_eq!(fixture.view()["message"], "Wrote Dana.");
    assert_eq!(fixture.view()["note"], note);
}

#[test]
fn one_that_started_and_said_nothing_is_never_started_over() {
    let mut fixture = Fixture::continuing();
    fixture.review("check-1", PlaybookStepVerdict::Passed);
    let (run_id, planned) = fixture.start(now());
    assert!(is_copy(&planned));
    // Also when the provider only refused the conversation: nobody can tell.
    fixture.agent_ends(&planned.session_id);
    assert!(fixture.runtime().end_finished_outside_actions(now()));
    assert_eq!(fixture.view()["state"], "unclear");
    assert!(fixture.nothing_starts(now() + 100 * HOUR));
    fixture.restart();
    assert!(fixture.nothing_starts(now() + 100 * HOUR));

    // A person may ask again, and it begins with the review once more.
    let project = fixture.run.project.clone();
    fixture
        .runtime()
        .handle(
            "playbook.actionRunAgain",
            json!({"projectId": project, "actionRunId": run_id}),
        )
        .unwrap();
    let (_, plan) = fixture.plan(now() + HOUR);
    let again = planned_evaluator(&plan);
    assert_eq!(
        after(&again.launch, "--resume"),
        after(&planned.launch, "--resume")
    );
}

/// review (PR opened) | on development, acts | on master, acts
fn three_lines(fixture: &mut Fixture) {
    let project = fixture.run.project.clone();
    let runtime = fixture.runtime();
    let playbook = runtime.playbook_value(&project).unwrap();
    let mut review = playbook["milestones"][0].clone();
    for gone in ["routineId", "onNo"] {
        review.as_object_mut().unwrap().remove(gone);
    }
    // Left out, it would keep the one it has.
    review["onYesActions"] = json!([]);
    let mut plain = review.clone();
    plain.as_object_mut().unwrap().remove("teamAgentId");
    let line = |id: &str, branch: &str| {
        let mut step = plain.clone();
        step["id"] = json!(id);
        step["title"] = json!(format!("On {branch}"));
        step["deterministicCheck"] = json!({"kind": "changeReachedBranch", "baseBranch": branch});
        step["onYesActions"] = json!([{
            "kind": "agent",
            "name": format!("Tell about {branch}"),
            "teamAgentId": REVIEWER,
            "instructions": "Write Dana what you noted.",
            "tools": [SEND],
            "continuesStep": review["id"],
        }]);
        step
    };
    let milestones = json!([
        review,
        line("on-development", "development"),
        line("on-master", "master")
    ]);
    runtime
        .update_playbook(
            json!({
                "projectId": project,
                "activePipelineName": playbook["activePipelineName"],
                "milestones": milestones,
                "savedPipelines": [],
                "independentLines": true,
                "expectedPlaybookRevision": playbook["revision"],
                "expectedRevision": runtime.state_revision(),
            }),
            (0..3).map(|index| format!("new-{index}")).collect(),
            NOW,
        )
        .unwrap();
}

/// The change reaches `branch`, and TermLoop itself answers the step there.
fn reaches(fixture: &mut Fixture, branch: &str, at: u64) {
    let project = fixture.run.project.clone();
    let runtime = fixture.runtime();
    runtime
        .store
        .apply_pull_request_landing_update(
            &runtime.write_authority,
            PullRequestLandingUpdate {
                landings: vec![TaskLanding {
                    task_id: "pr-task".into(),
                    branch: branch.into(),
                    commit_oid: "1".repeat(40),
                    pull_request_number: Some(7),
                    landed_at_epoch_ms: at,
                    before_followed: false,
                }],
                ..Default::default()
            },
        )
        .unwrap();
    let capability = runtime
        .claim_next_playbook_step_or_idle(&project, format!("reached-{branch}"), at)
        .unwrap()
        .capability
        .expect("the step on the branch is due");
    let plan = runtime.plan_deterministic_step_check(&capability).unwrap();
    assert!(matches!(
        runtime
            .apply_deterministic_step_check(plan.observe(), at)
            .unwrap(),
        DeterministicStepOutcome::Recorded { .. }
    ));
}

#[test]
fn actions_on_later_lines_go_on_with_the_review_days_later_and_after_a_restart() {
    let mut fixture = Fixture::new();
    three_lines(&mut fixture);
    let review = fixture.review("check-1", PlaybookStepVerdict::Passed);
    let began = Some(fixture.known()[0].resume_ref.native_session_id.clone());
    assert!(fixture.nothing_starts(now()));

    fixture.restart();
    let later = now() + 3 * DAY;
    reaches(&mut fixture, "development", later);
    let (first_run, plan) = fixture.plan(later);
    let first = planned_evaluator(&plan);
    assert!(is_copy(&first));
    assert_eq!(after(&first.launch, "--resume"), began);
    let title = fixture.run.runtime.store.playbook_configurations()[0].milestones[0]
        .title
        .clone();
    let prompt = first.launch.delivered_prompt().unwrap();
    assert!(prompt.contains(&format!(r#""step":"{title}""#)));

    // The other line's action begins with the same review, at the same time:
    // each works in a copy, so neither waits for the other or sees its work.
    reaches(&mut fixture, "master", later + DAY);
    assert!(
        fixture
            .runtime()
            .outside_actions
            .runs
            .contains_key(&first_run)
    );
    let mut plans = fixture.runtime().plan_due_outside_actions(later + DAY).0;
    let second = planned_evaluator(&plans.remove(0).1);
    assert!(is_copy(&second));
    assert_eq!(after(&second.launch, "--resume"), began);
    assert_ne!(second.session_id, first.session_id);
    assert_ne!(second.session_id, review.session_id);
}

#[test]
fn a_newer_commit_since_an_earlier_step_is_said() {
    let mut fixture = Fixture::new();
    three_lines(&mut fixture);
    fixture.review("check-1", PlaybookStepVerdict::Passed);
    fixture.change_known(|known| known.head_commit = Some(HEAD_B.into()));
    let at = now() + HOUR;
    reaches(&mut fixture, "development", at);
    let (_, plan) = fixture.plan(at);
    let planned = planned_evaluator(&plan);
    assert!(is_copy(&planned));
    let prompt = planned.launch.delivered_prompt().unwrap();
    assert!(prompt.contains(r#""changedSince":true"#));
}

#[test]
fn only_the_same_agents_own_or_earlier_step_can_be_saved() {
    let mut fixture = Fixture::new();
    three_lines(&mut fixture);
    let project = fixture.run.project.clone();
    let playbook = fixture.runtime().playbook_value(&project).unwrap();
    let mut save = |change: &dyn Fn(&mut Value)| {
        let mut milestones = playbook["milestones"].clone();
        for step in milestones.as_array_mut().unwrap() {
            step.as_object_mut().unwrap().remove("routineId");
        }
        change(&mut milestones);
        let runtime = fixture.runtime();
        runtime.update_playbook(
            json!({
                "projectId": project,
                "activePipelineName": playbook["activePipelineName"],
                "milestones": milestones,
                "savedPipelines": [],
                "independentLines": true,
                "expectedPlaybookRevision": runtime.playbook_value(&project).unwrap()["revision"],
                "expectedRevision": runtime.state_revision(),
            }),
            (0..3).map(|index| format!("other-{index}")).collect(),
            NOW,
        )
    };
    let missing = refusal(save(&|steps| {
        steps[1]["onYesActions"][0]["continuesStep"] = json!("gone")
    }));
    assert!(
        missing.contains("a step this workflow does not have"),
        "{missing}"
    );
    let later = refusal(save(&|steps| {
        steps[1]["onYesActions"][0]["continuesStep"] = json!("on-master")
    }));
    assert!(later.contains("comes later"), "{later}");
    for agent in [json!("environment-verifier"), Value::Null] {
        let other = refusal(save(&|steps| {
            let action = steps[1]["onYesActions"][0].as_object_mut().unwrap();
            action.remove("teamAgentId");
            if !agent.is_null() {
                action.insert("teamAgentId".into(), agent.clone());
            }
        }));
        assert!(
            other.contains("needs the Team agent that answers that step"),
            "{other}"
        );
    }
    // Neither can the step be given to another agent under it.
    let moved = refusal(save(&|steps| {
        steps[0]["teamAgentId"] = json!("environment-verifier")
    }));
    assert!(moved.contains("needs the Team agent"), "{moved}");
    save(&|_| {}).unwrap();
}
