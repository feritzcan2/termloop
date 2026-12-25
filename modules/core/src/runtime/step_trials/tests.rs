use serde_json::{Value, json};
use termloop_domain::{
    PlaybookDeterministicCheck, PlaybookDeterministicCheckKind, PlaybookStepVerdict, StepHelpState,
};

use super::helper::{StepWayCall, StepWayOutcome};
use super::*;
use crate::runtime::playbook_evaluation::run_commands::tests::Run;
use crate::runtime::playbook_evaluation::workspace::tests::{
    forget_leases, free_workspaces, install_fake, leased_container,
};
use crate::session_launch::{AgentMcpRole, PlannedEvaluator, planned_evaluator};
use termloop_teams_containers::test_support::{FakeCli, exited};
use termloop_teams_containers::{ContainerProgram, ContainerRuntime, RunCommandOutput};

pub(crate) const HELPER: &str = "helper-token";
/// A command that fails in every container of these tests.
const BROKEN: &str = "npm run broken";

/// One Project whose first step an agent answers that runs commands.
struct Learning {
    run: Run,
    checks: usize,
    /// How far the server's clock is ahead.
    ahead: u64,
}

pub(crate) fn containers(runtime: &mut CoreRuntime, root: &std::path::Path) {
    let cli = FakeCli::new(|call| {
        let fails = call.last().is_some_and(|last| last.contains(BROKEN));
        exited(i32::from(fails), if fails { "no such script" } else { "" })
    });
    runtime.configure_run_containers(std::sync::Arc::new(ContainerRuntime::with_cli(
        ContainerProgram::Docker,
        root,
        cli,
    )));
}

/// One pass of the server's loop over what is planned and may start.
pub(crate) fn helper_starts(
    runtime: &mut CoreRuntime,
    now: u64,
) -> Option<(String, PlannedEvaluator)> {
    let (due, _) = runtime.plan_due_step_helps(now);
    assert!(due.len() <= 1);
    let prepared = due.into_iter().next()?.prepare();
    let (run_id, plan) = runtime.settle_step_help(prepared, now)?;
    Some((run_id, planned_evaluator(&plan)))
}

pub(crate) fn submits(runtime: &mut CoreRuntime, params: Value) -> Value {
    match runtime.plan_step_way(HELPER, params).unwrap() {
        StepWayCall::Answered(answer) => answer,
        StepWayCall::Proves(proof) => {
            let outcome = proof.execute();
            runtime.settle_step_way(&proof, outcome)
        }
    }
}

pub(crate) fn way(command: &str) -> Value {
    json!({"commands": [{"command": command}], "hints": ["The unit tests need no database."]})
}

impl Learning {
    fn new() -> Self {
        let mut run = Run::new("run");
        run.enable();
        let root = run.root.clone();
        containers(&mut run.runtime, &root);
        let mut learning = Self {
            run,
            checks: 0,
            ahead: 0,
        };
        learning.pass();
        learning
    }

    fn now(&self) -> u64 {
        termloop_platform::current_epoch_ms() + self.ahead
    }

    fn pass(&mut self) -> bool {
        let now = self.now();
        self.run.runtime.end_finished_step_helps(now);
        // Records carry the real time.
        self.run
            .runtime
            .advance_step_trials(termloop_platform::current_epoch_ms())
    }

    fn trial_of(&self, step: usize) -> PlaybookStepTrial {
        let playbook = self
            .run
            .runtime
            .store
            .playbook_for_project(&self.run.project);
        let trials = &playbook.unwrap().milestones[step].trials;
        assert_eq!(trials.len(), 1, "{trials:?}");
        trials[0].clone()
    }

    fn trial(&self) -> PlaybookStepTrial {
        self.trial_of(0)
    }

    fn shown(&mut self) -> Value {
        self.run
            .runtime
            .handle("playbook.get", json!({"projectId": self.run.project}))
            .unwrap()
    }

    /// The step's agent starts for the change, asked by the step itself.
    fn check_starts(&mut self) -> (String, PlannedEvaluator) {
        // Two runs never begin in the same millisecond on a server.
        std::thread::sleep(std::time::Duration::from_millis(2));
        self.sweep();
        self.checks += 1;
        let id = format!("check-{}", self.checks);
        let (now, project) = (
            termloop_platform::current_epoch_ms(),
            self.run.project.clone(),
        );
        // Asked anew, as when the change got another commit.
        let runtime = &mut self.run.runtime;
        runtime.forget_answered_steps(&["pr-task".into()]);
        let routine = runtime
            .store
            .playbook_for_project(&project)
            .unwrap()
            .milestones[0]
            .routine_id
            .clone();
        runtime
            .run_task_routine_now(&routine, "pr-task", now)
            .unwrap();
        let claim = self
            .run
            .runtime
            .claim_next_playbook_step_or_idle(&project, id.clone(), now)
            .unwrap();
        assert!(claim.capability.is_some(), "the step is not asked");
        install_fake(&mut self.run.runtime, &claim);
        let plan = self.run.plan(&claim);
        (id, plan)
    }

    /// The containers of what is over are gone.
    fn sweep(&mut self) {
        let runtime = &mut self.run.runtime;
        free_workspaces(runtime);
        for ended in runtime.take_ended_run_containers() {
            runtime.settle_ended_run_container(ended, true);
        }
    }

    fn ran_a_command(&mut self, run_id: &str) {
        let container = leased_container(&self.run.runtime, run_id);
        self.run.runtime.note_run_command(
            &container,
            &RunCommandOutput {
                exit_code: Some(0),
                timed_out: false,
                output: String::new(),
                output_bytes_left_out: 0,
                commands_left: 1,
                seconds_left: 1,
            },
        );
    }

    /// It answers after it ran one command.
    fn check_answers(&mut self, verdict: PlaybookStepVerdict) -> String {
        let (id, plan) = self.check_starts();
        self.pass();
        self.ran_a_command(&id);
        self.run.answer(&plan.session_id, &id, verdict);
        self.pass();
        id
    }

    /// Something of the server ends it without an answer.
    fn check_breaks(&mut self) -> String {
        let (id, _) = self.check_starts();
        self.pass();
        self.run
            .runtime
            .fail_playbook_evaluation_launch(&id)
            .unwrap();
        self.pass();
        id
    }

    /// A person starts the trial for the change, which the server then runs.
    fn by_hand(&mut self, step: usize) -> (String, PlannedEvaluator) {
        self.sweep();
        let id = self.step_id(step);
        let started = self
            .run
            .runtime
            .handle(
                "playbook.tryStep",
                json!({"projectId": self.run.project, "taskId": "pr-task", "milestoneId": id}),
            )
            .unwrap();
        let id = started["trialId"].as_str().unwrap().to_owned();
        (id, self.requested())
    }

    fn requested(&mut self) -> PlannedEvaluator {
        self.sweep();
        let claim = self.run.runtime.take_requested_step_trials().remove(0);
        install_fake(&mut self.run.runtime, &claim);
        self.run.plan(&claim)
    }

    fn helper(&mut self) -> Option<(String, PlannedEvaluator)> {
        self.sweep();
        let now = self.now();
        let (run_id, plan) = helper_starts(&mut self.run.runtime, now)?;
        self.run.register_as(
            &plan.session_id,
            AgentMcpRole::StepHelper {
                run_id: run_id.clone(),
            },
            HELPER,
        );
        Some((run_id, plan))
    }

    fn submit(&mut self, params: Value) -> Value {
        submits(&mut self.run.runtime, params)
    }

    fn set(&mut self, step: usize, on: bool) -> Result<Value, CoreError> {
        let id = self.step_id(step);
        self.run.runtime.handle(
            "playbook.stepTrialSet",
            json!({"projectId": self.run.project, "milestoneId": id, "on": on}),
        )
    }

    fn step_id(&self, step: usize) -> String {
        let playbook = self
            .run
            .runtime
            .store
            .playbook_for_project(&self.run.project);
        playbook.unwrap().milestones[step].id.clone()
    }

    /// Whether the server's next pass would ask the step.
    fn is_asked(&mut self) -> bool {
        let now = self.now();
        let due = self.run.runtime.admit_due_playbook_steps(now);
        for claim in &due {
            let capability = claim.capability.as_ref().unwrap();
            self.run.runtime.release_steward_routine_claim(capability);
        }
        !due.is_empty()
    }

    fn edit(&mut self, change: impl FnOnce(&mut termloop_domain::PlaybookMilestone)) {
        let runtime = &mut self.run.runtime;
        let mut playbook = runtime
            .store
            .playbook_for_project(&self.run.project)
            .unwrap()
            .clone();
        playbook.revision += 1;
        change(&mut playbook.milestones[0]);
        let revision = runtime.state_revision();
        runtime
            .store
            .set_playbook_configuration(&runtime.write_authority, playbook, revision)
            .unwrap();
    }

    fn restart(&mut self) {
        let path = self.run.root.join("state.json");
        let now = self.now();
        let runtime = &mut self.run.runtime;
        runtime.store = termloop_store::Store::open(path).unwrap();
        runtime
            .store
            .interrupt_step_helps_on_restart(&runtime.write_authority, now)
            .unwrap();
        runtime.step_helpers = Default::default();
        forget_leases(runtime);
    }
}

#[test]
fn the_first_run_of_a_step_is_its_trial_and_counts() {
    let mut learning = Learning::new();
    // Nothing started by it, and nobody was asked.
    assert_eq!(learning.trial().state, State::Open);
    assert_eq!(learning.trial_of(1).state, State::Open);
    assert!(!learning.pass());
    let (id, plan) = learning.check_starts();
    assert!(learning.pass());
    assert_eq!(learning.trial().state, State::Running);
    learning
        .run
        .answer(&plan.session_id, &id, PlaybookStepVerdict::Passed);
    learning.pass();
    // It ran no command, so there is nothing to find out.
    let trial = learning.trial();
    assert_eq!((trial.state, &trial.runs), (State::Done, &vec![id.clone()]));
    let project = learning.run.project.clone();
    let view = learning
        .run
        .runtime
        .playbook_runtime(json!({"projectId": project}))
        .unwrap();
    assert_eq!(view["stepTrials"][0]["id"], json!(id));
    assert_eq!(view["stepTrials"][0]["first"], true);
    // Its answer is the step's.
    let progress = learning.run.runtime.store.playbook_step_progress();
    assert_eq!(progress.len(), 1);
    assert_eq!(progress[0].verdict, PlaybookStepVerdict::Passed);
    let listed = learning
        .run
        .runtime
        .handle(
            "agentRun.get",
            json!({"projectId": project, "kind": "check", "id": id}),
        )
        .unwrap();
    // Unlike one that is only shown, it counts.
    assert_eq!(listed["run"]["first"], true);
    assert_eq!(listed["run"].get("trial"), None);
    assert!(!learning.pass());
}

#[test]
fn a_trial_turned_off_stays_off_until_it_is_asked_for() {
    let mut learning = Learning::new();
    learning.set(0, false).unwrap();
    assert_eq!(learning.trial().state, State::Off);
    learning.check_answers(PlaybookStepVerdict::Waiting);
    assert_eq!(learning.trial().state, State::Off);
    assert!(learning.helper().is_none());
    learning.set(0, true).unwrap();
    assert_eq!(learning.trial().state, State::Open);
    // The run before says nothing now.
    learning.pass();
    assert_eq!(learning.trial().state, State::Open);

    let wrong = learning.step_id(0);
    let refused = learning.run.runtime.handle(
        "playbook.stepTrialSet",
        json!({"projectId": learning.run.project, "milestoneId": wrong, "answer": "yes", "on": true}),
    );
    assert!(matches!(refused, Err(CoreError::InvalidParams(_))));
}

#[test]
fn another_question_opens_the_trial_again_and_another_name_does_not() {
    let mut learning = Learning::new();
    learning.set(0, false).unwrap();
    learning.set(0, true).unwrap();
    let (id, plan) = learning.check_starts();
    learning.pass();
    assert!(learning.set(0, true).is_err());
    learning
        .run
        .answer(&plan.session_id, &id, PlaybookStepVerdict::Waiting);
    learning.pass();
    learning.edit(|step| step.title = "Another name".into());
    assert!(!learning.pass());
    assert_eq!(learning.trial().state, State::Done);
    learning.edit(|step| step.team_agent_id = None);
    assert!(learning.pass());
    assert_eq!(learning.trial().state, State::Open);
    learning.edit(|step| {
        step.deterministic_check = Some(PlaybookDeterministicCheck {
            kind: PlaybookDeterministicCheckKind::PullRequestMerged,
            base_branch: None,
        })
    });
    learning.pass();
    let playbook = learning
        .run
        .runtime
        .store
        .playbook_for_project(&learning.run.project);
    assert!(playbook.unwrap().milestones[0].trials.is_empty());
}

#[test]
fn what_worked_in_a_clean_container_reaches_the_next_run() {
    let mut learning = Learning::new();
    let first = learning.check_answers(PlaybookStepVerdict::Waiting);
    assert_eq!(learning.trial().state, State::Helping);
    let before = learning.shown();
    let (run_id, plan) = learning.helper().unwrap();
    // One at a time, and it is seen.
    let now = learning.now();
    assert!(learning.run.runtime.plan_due_step_helps(now).0.is_empty());
    assert!(!learning.run.runtime.release_ended_evaluation_workspaces());
    let help = learning.run.runtime.store.step_helps()[0].clone();
    assert_eq!((&help.id, &help.run_id), (&run_id, &first));
    assert_eq!(help.state, StepHelpState::Running);
    let prompt = plan.launch.delivered_prompt().unwrap();
    assert!(prompt.contains(r#""outcome":"waiting""#), "{prompt}");
    let arguments = plan.launch.args().join(" ");
    assert!(arguments.contains("step_way_submit"));
    assert!(!arguments.contains("playbook_evaluation_complete"));
    assert!(learning.run.runtime.run_container_of(HELPER).is_ok());

    // What does not work there is not kept, nor what proves nothing.
    let refused = learning.submit(json!({"way": way(BROKEN)}));
    assert_eq!(refused["status"], "refused");
    assert_eq!(refused["submissionsLeft"], 3);
    assert_eq!(refused["output"], "no such script");
    for nothing in ["echo done", "npm test || true"] {
        let refused = learning.submit(json!({"way": way(nothing)}));
        assert_eq!(refused["submissionsLeft"], 3, "{nothing}");
    }
    assert_eq!(learning.trial().way, None);

    let saved = learning.submit(json!({"way": way("npm test")}));
    assert_eq!(saved, json!({"status": "saved", "submissionsLeft": 0}));
    assert_eq!(learning.trial().state, State::Done);
    assert!(learning.run.runtime.run_container_of(HELPER).is_err());
    let help = &learning.run.runtime.store.step_helps()[0];
    assert_eq!(help.state, StepHelpState::Succeeded);

    // The step is asked what it was asked before, by the same agent.
    let mut after = learning.shown();
    let learnt = after["playbook"]["milestones"][0]["trials"].take();
    assert_eq!(learnt[0]["way"]["commands"][0]["command"], "npm test");
    assert_eq!(learnt[0]["way"]["needs"], json!([]));
    let mut before = before;
    before["playbook"]["milestones"][0]["trials"].take();
    assert_eq!(after["playbook"], before["playbook"]);

    let (_, plan) = learning.check_starts();
    let prompt = plan.launch.delivered_prompt().unwrap();
    assert!(prompt.contains(r#""command":"npm test""#));
    // Only the first run was the trial.
    learning.pass();
    assert_eq!(learning.trial().runs, vec![first]);
}

#[test]
fn a_helper_can_name_neither_question_nor_rights_and_leaves_a_proposal() {
    let mut learning = Learning::new();
    learning.check_answers(PlaybookStepVerdict::Waiting);
    learning.helper().unwrap();
    for field in ["completeWhen", "teamAgentId", "permission", "network"] {
        let refused = learning
            .run
            .runtime
            .plan_step_way(HELPER, json!({field: "x", "way": way("npm test")}));
        assert!(
            matches!(refused, Err(CoreError::InvalidParams(_))),
            "{field}"
        );
    }
    let secret =
        learning.submit(json!({"proposal": "Use ghp_0123456789abcdefghijABCDEFGHIJ012345."}));
    assert_eq!(secret["status"], "refused");
    let noted = learning.submit(json!({"proposal": "Let the agent reach\nregistry.acme.test."}));
    assert_eq!(noted["status"], "noted");
    let trial = learning.trial();
    assert_eq!(trial.state, State::Done);
    assert_eq!(
        trial.proposal.as_deref(),
        Some("Let the agent reach registry.acme.test.")
    );
}

#[test]
fn a_technical_end_is_repeated_for_the_same_change_twice_at_most() {
    let mut learning = Learning::new();
    let mut runs = Vec::new();
    for round in 0..3 {
        runs.push(learning.check_breaks());
        assert_eq!(learning.trial().runs, runs);
        if round == 2 {
            break;
        }
        assert_eq!(learning.trial().state, State::Helping);
        // Asked now it would only end the same way.
        learning.ahead += 5 * 60_000;
        learning.pass();
        assert!(!learning.is_asked());
        learning.helper().unwrap();
        let said = learning.submit(json!({"way": {"hints": ["Try again."]}}));
        assert_eq!(said["status"], "refused");
        let saved = learning.submit(json!({"way": way("npm test")}));
        assert_eq!(saved["status"], "saved");
        assert_eq!(learning.trial().state, State::Running);
        learning.pass();
        assert!(learning.trial().repeats);
        assert!(learning.is_asked());
    }
    let trial = learning.trial();
    assert_eq!(trial.state, State::Failed);
    assert!(trial.missing.is_some());
    assert!(trial.way.is_some());
    assert!(learning.helper().is_none());
    // The step goes on as ever, and its first answer ends the failure.
    learning.check_answers(PlaybookStepVerdict::Waiting);
    learning.pass();
    assert_eq!(learning.trial().state, State::Helping);
    assert_eq!(learning.trial().missing, None);
}

#[test]
fn a_helper_that_finds_nothing_says_what_is_missing() {
    let mut learning = Learning::new();
    learning.check_breaks();
    learning.helper().unwrap();
    let noted = learning.submit(json!({"missing": "The tests need a licence file."}));
    assert_eq!(noted["status"], "noted");
    let trial = learning.trial();
    assert_eq!(trial.state, State::Failed);
    assert_eq!(
        trial.missing.as_deref(),
        Some("The tests need a licence file.")
    );
    learning.ahead += 24 * 60 * 60_000;
    assert!(learning.is_asked());
    learning.set(0, true).unwrap();
    assert_eq!(learning.trial().state, State::Open);
    assert_eq!(learning.trial().missing, None);
}

#[test]
fn a_no_for_a_technical_reason_is_asked_again_with_the_way() {
    let mut learning = Learning::new();
    learning.check_answers(PlaybookStepVerdict::Blocked);
    learning.helper().unwrap();
    let saved = learning.submit(json!({"way": way("npm test"), "endedForTechnicalReason": true}));
    assert_eq!(saved["status"], "saved");
    assert_eq!(learning.trial().state, State::Running);
    let second = learning.check_answers(PlaybookStepVerdict::Waiting);
    assert_eq!(learning.trial().runs.last(), Some(&second));
}

#[test]
fn a_step_that_worked_gets_its_helper_again_after_two_technical_ends() {
    let mut learning = Learning::new();
    learning.check_answers(PlaybookStepVerdict::Waiting);
    learning.helper().unwrap();
    learning.submit(json!({"way": way("npm test")}));
    learning.check_breaks();
    assert_eq!(learning.trial().state, State::Done);
    let second = learning.check_breaks();
    learning.pass();
    let trial = learning.trial();
    assert_eq!((trial.state, trial.technical), (State::Helping, true));
    assert_eq!(trial.runs, vec![second]);
    assert!(trial.way.is_some());
}

#[test]
fn a_restart_goes_on_with_another_helper_and_never_for_ever() {
    let mut learning = Learning::new();
    learning.check_breaks();
    for round in 1..=3 {
        let (run_id, _) = learning.helper().unwrap();
        learning.restart();
        assert_eq!(learning.run.runtime.store.step_helps()[0].id, run_id);
        assert_eq!(
            learning.run.runtime.store.step_helps()[0].state,
            StepHelpState::Interrupted
        );
        learning.pass();
        let trial = learning.trial();
        assert_eq!((trial.state, trial.begun), (State::Helping, round));
        // The check itself is not repeated for it.
        assert_eq!(trial.runs.len(), 1);
    }
    assert!(learning.helper().is_none());
    assert_eq!(learning.trial().state, State::Failed);
}

#[test]
fn a_check_the_restart_ended_is_no_trial() {
    let mut learning = Learning::new();
    let (id, _) = learning.check_starts();
    learning.pass();
    assert_eq!(learning.trial().runs, vec![id.clone()]);
    learning
        .run
        .runtime
        .interrupt_evaluation_record(&id, Outcome::Interrupted, "The server restarted.")
        .unwrap();
    learning.pass();
    let trial = learning.trial();
    assert_eq!((trial.state, trial.runs.len()), (State::Open, 0));
}

#[test]
fn a_helper_ends_with_its_agent_its_time_or_another_question() {
    for (reason, state) in [
        ("exit", State::Done),
        ("time", State::Done),
        ("question", State::Open),
    ] {
        let mut learning = Learning::new();
        learning.check_answers(PlaybookStepVerdict::Waiting);
        let (_, plan) = learning.helper().unwrap();
        let runtime = &mut learning.run.runtime;
        match reason {
            "exit" => {
                runtime
                    .store
                    .mark_session_exited(&runtime.write_authority, &plan.session_id)
                    .unwrap();
            }
            "time" => learning.ahead += 2 * 60 * 60_000,
            _ => learning.edit(|step| step.team_agent_id = None),
        }
        learning.pass();
        learning.pass();
        assert_eq!(learning.trial().state, state, "{reason}");
        let help = &learning.run.runtime.store.step_helps()[0];
        assert_eq!(help.state, StepHelpState::Failed, "{reason}");
        assert!(help.detail.is_some());
    }
}

#[test]
fn a_proof_whose_helper_is_over_saves_nothing() {
    let mut learning = Learning::new();
    learning.check_answers(PlaybookStepVerdict::Waiting);
    learning.helper().unwrap();
    let call = learning
        .run
        .runtime
        .plan_step_way(HELPER, json!({"way": way("npm test")}))
        .unwrap();
    let StepWayCall::Proves(proof) = call else {
        panic!("its commands are tried first");
    };
    let second = learning.submit(json!({"way": way("npm test")}));
    assert_eq!(second["status"], "refused");
    learning.edit(|step| step.team_agent_id = None);
    learning.pass();
    let outcome = proof.execute();
    let answer = learning.run.runtime.settle_step_way(&proof, outcome);
    assert_eq!(answer["status"], "refused");
    assert_eq!(learning.trial().way, None);
    let _ = StepWayOutcome::unknown();
}

fn leaving_out(shown_by: &str) -> Value {
    json!({
        "commands": [{"command": "npm test -- --skip cloud"}],
        "leftOut": [{
            "tests": "Cloud storage tests",
            "count": 7,
            "reason": "cannotRunHere",
            "why": "They need a sign-in to a cloud service.",
            "filter": "--skip cloud",
            "shownBy": shown_by,
        }],
    })
}

#[test]
fn what_works_without_a_change_is_never_left_out() {
    let mut learning = Learning::new();
    learning.check_answers(PlaybookStepVerdict::Waiting);
    learning.helper().unwrap();
    // Not tried at all: it would fail whatever the tests do.
    for nothing in ["npm test cloud && false", "exit 1"] {
        let refused = learning.submit(json!({"way": leaving_out(nothing)}));
        assert_eq!(refused["submissionsLeft"], 4, "{nothing}");
    }
    let mut unfiltered = leaving_out(BROKEN);
    unfiltered["commands"][0]["command"] = json!("npm test");
    let refused = learning.submit(json!({"way": unfiltered}));
    assert_eq!(refused["status"], "refused");

    let refused = learning.submit(json!({"way": leaving_out("npm test cloud")}));
    assert_eq!(refused["status"], "refused");
    let reason = refused["reason"].as_str().unwrap();
    assert!(reason.contains("nothing of it may be left out"), "{reason}");
    assert_eq!(learning.trial().way, None);

    let saved = learning.submit(json!({"way": leaving_out(BROKEN)}));
    assert_eq!(saved["status"], "saved");
    let way = learning.trial().way.unwrap();
    assert_eq!(way.left_out[0].count, 7);
    assert!(termloop_domain::valid_commit_oid(
        &way.seen_at_commit.unwrap()
    ));
    let shown = learning.shown();
    let shown = &shown["playbook"]["milestones"][0]["trials"][0]["way"];
    assert_eq!(shown["leftOut"][0]["reason"], "cannotRunHere");
    assert!(shown["seenAtCommit"].is_string());
}

#[test]
fn a_later_run_leaves_it_out_and_its_answer_never_hides_that() {
    let mut learning = Learning::new();
    learning.check_answers(PlaybookStepVerdict::Waiting);
    learning.helper().unwrap();
    learning.submit(json!({"way": leaving_out(BROKEN)}));

    let (id, plan) = learning.check_starts();
    let prompt = plan.launch.delivered_prompt().unwrap();
    assert!(prompt.contains(r#""tests":"Cloud storage tests""#));
    assert!(prompt.contains("Leaving them out is never a pass."));

    let runtime = &learning.run.runtime;
    let step = learning.step_id(0);
    let names = |evidence: &str| {
        runtime.naming_what_was_left_out(&learning.run.project, &step, &id, evidence.into())
    };
    // It ran nothing without them.
    assert_eq!(names("All tests pass."), "All tests pass.");
    runtime
        .playbook_evaluation
        .journals()
        .command_begins(&id, "npm test -- --skip cloud");
    let said = "Not run here: cloud storage tests; CI ran them.";
    assert_eq!(names(said), said);
    let named = names("All tests pass.");
    assert!(named.starts_with("All tests pass. Not run here"), "{named}");
    assert!(named.contains("Cloud storage tests (7): They need a sign-in"));
    let long = names(&"ğ".repeat(termloop_domain::PLAYBOOK_EVIDENCE_MAX_BYTES / 2));
    assert!(long.len() <= termloop_domain::PLAYBOOK_EVIDENCE_MAX_BYTES);
    assert!(long.contains("Cloud storage tests (7)"));

    learning
        .run
        .answer(&plan.session_id, &id, PlaybookStepVerdict::Passed);
    let progress = learning.run.runtime.store.playbook_step_progress();
    let evidence = &progress[0].evidence;
    assert!(evidence.contains("Cloud storage tests (7)"), "{evidence}");
}

/// The step's way was proved that long ago.
fn gets_older(learning: &mut Learning, by_ms: u64) {
    let step = learning.step_id(0);
    let mut trial = learning.trial();
    let way = trial.way.as_mut().unwrap();
    way.seen_at_epoch_ms = way.seen_at_epoch_ms.map(|at| at - by_ms);
    let runtime = &mut learning.run.runtime;
    runtime
        .store
        .keep_step_trials(
            &runtime.write_authority,
            &learning.run.project,
            vec![(step, vec![trial])],
        )
        .unwrap();
}

#[test]
fn what_is_left_out_is_proved_again_and_comes_back_by_itself() {
    const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
    let mut learning = Learning::new();
    learning.check_answers(PlaybookStepVerdict::Waiting);
    learning.helper().unwrap();
    learning.submit(json!({"way": leaving_out(BROKEN)}));
    learning.check_answers(PlaybookStepVerdict::Waiting);
    assert_eq!(learning.trial().state, State::Done);

    // After some days the helper looks again, with the next run.
    gets_older(&mut learning, 4 * DAY_MS);
    assert!(!learning.pass() || learning.trial().state != State::Open);
    learning.check_answers(PlaybookStepVerdict::Waiting);
    learning.pass();
    assert_eq!(learning.trial().state, State::Helping);
    let (_, plan) = learning.helper().unwrap();
    assert!(
        plan.launch
            .delivered_prompt()
            .unwrap()
            .contains("Cloud storage tests")
    );
    // It cannot drop the name and go on leaving them out.
    let mut silent = leaving_out(BROKEN);
    silent["leftOut"] = json!([]);
    let refused = learning.submit(json!({"way": silent}));
    assert_eq!(refused["status"], "refused");
    // It found nothing out, so nothing is left out any more.
    learning.submit(json!({}));
    assert_eq!(learning.trial().state, State::Done);
    assert_eq!(learning.trial().way, None);
}

#[test]
fn another_environment_brings_back_what_was_left_out() {
    let mut learning = Learning::new();
    learning.check_answers(PlaybookStepVerdict::Waiting);
    learning.helper().unwrap();
    learning.submit(json!({"way": leaving_out(BROKEN)}));
    let project = learning.run.project.clone();
    let step = learning.step_id(0);
    let told = |learning: &Learning| {
        let runtime = &learning.run.runtime;
        runtime.told_step_way(&project, &step, None)
    };
    assert!(told(&learning).is_some());
    let mut environment =
        crate::runtime::playbook_evaluation::run_commands::tests::configuration(&project);
    environment.network = termloop_domain::RunNetwork::Internet;
    learning.run.save(environment);
    assert!(told(&learning).is_none());
}

#[test]
fn a_person_changes_the_way_with_the_workflow() {
    let mut learning = Learning::new();
    let step = learning.step_id(0);
    let shown = learning.shown();
    let playbook = &shown["playbook"];
    let mut milestones = playbook["milestones"].clone();
    for milestone in milestones.as_array_mut().unwrap() {
        let milestone = milestone.as_object_mut().unwrap();
        milestone.remove("routineId");
        milestone.remove("trials");
        for field in ["onYes", "onNo", "onYesActions", "onNoActions"] {
            if milestone.get(field) == Some(&Value::Null) {
                milestone.remove(field);
            }
        }
    }
    let mut update = |ways: Value| {
        let mut milestones = milestones.clone();
        milestones[0]["ways"] = ways;
        let runtime = &mut learning.run.runtime;
        let playbook = runtime.store.playbook_for_project(&learning.run.project);
        let params = json!({
            "projectId": learning.run.project,
            "expectedPlaybookRevision": playbook.unwrap().revision,
            "expectedRevision": runtime.state_revision(),
            "activePipelineName": shown["playbook"]["activePipelineName"],
            "milestones": milestones,
            "savedPipelines": [],
        });
        runtime.update_playbook(params, vec![], termloop_platform::current_epoch_ms())
    };
    assert!(update(json!([{"way": way("npm\ntest")}])).is_err());
    assert!(update(json!([{"answer": "yes", "kind": "agent", "way": way("npm test")}])).is_err());
    // Only a trial sees tests fail without a change.
    assert!(update(json!([{"way": leaving_out(BROKEN)}])).is_err());
    update(json!([{"way": way("npm test")}])).unwrap();
    learning.pass();
    let project = learning.run.project.clone();
    let runtime = &learning.run.runtime;
    let told = runtime.told_step_way(&project, &step, None).unwrap();
    assert_eq!(told.way.commands[0].command, "npm test");
    assert_eq!(learning.trial().state, State::Open);
}

#[test]
fn what_the_environment_lacks_goes_to_the_projects_own_setup_once() {
    let mut learning = Learning::new();
    learning.check_breaks();
    // A person made this environment, so nobody replaces it.
    learning.helper().unwrap();
    let refused = learning.submit(json!({"environmentLacks": "libpq"}));
    assert_eq!(refused["status"], "refused");

    let mut learning = Learning::new();
    let project = learning.run.project.clone();
    learning.run.save(termloop_domain::ProjectRunEnvironment {
        source: Some(termloop_domain::RunEnvironmentSource::Agent),
        ..crate::runtime::playbook_evaluation::run_commands::tests::configuration(&project)
    });
    let runtime = &mut learning.run.runtime;
    runtime.prepare_environments_automatically();
    let mut automation = termloop_domain::EnvironmentAutomation::new(&project);
    automation.taken_over = true;
    automation.settled = true;
    automation.fingerprint = Some("a".into());
    runtime
        .store
        .keep_environment_automation(&runtime.write_authority, automation.clone())
        .unwrap();
    learning.check_breaks();
    learning.helper().unwrap();
    let noted = learning.submit(json!({"environmentLacks": "libpq"}));
    assert_eq!(noted["status"], "noted");
    let trial = learning.trial();
    assert_eq!((trial.state, trial.asked_for_setup), (State::Helping, true));
    let store = &learning.run.runtime.store;
    let wanted = store.environment_automation(&project).unwrap();
    assert!(!wanted.settled);
    assert!(wanted.wanted.as_deref().unwrap().contains("libpq"));
    assert!(
        store.step_helps()[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("libpq")
    );
    // The next helper begins once that is done, and may not ask for another.
    assert!(learning.helper().is_none());
    let runtime = &mut learning.run.runtime;
    runtime
        .store
        .keep_environment_automation(&runtime.write_authority, automation)
        .unwrap();
    learning.ahead += 10 * 60_000;
    learning.helper().unwrap();
    let refused = learning.submit(json!({"environmentLacks": "libpq"}));
    assert_eq!(refused["status"], "refused");
}

#[test]
fn the_memory_of_a_first_run_is_kept_and_told() {
    let mut learning = Learning::new();
    learning.check_breaks();
    let (project, run_id) = (
        learning.run.project.clone(),
        learning.trial().runs[0].clone(),
    );
    let runtime = &mut learning.run.runtime;
    runtime.note_trial_memory(&project, "another run", 900);
    assert_eq!(learning.trial().usage.memory_mb, None);
    let runtime = &mut learning.run.runtime;
    runtime.note_trial_memory(&project, &run_id, 1_900);
    assert_eq!(learning.trial().usage.memory_mb, Some(1_900));
}

#[test]
fn a_trial_by_hand_keeps_the_way_until_a_helper_proved_another() {
    let mut learning = Learning::new();
    learning.check_answers(PlaybookStepVerdict::Waiting);
    learning.helper().unwrap();
    learning.submit(json!({"way": way("npm test")}));
    let command = |learning: &Learning| {
        let way = learning.trial().way.unwrap();
        way.commands[0].command.clone()
    };

    // The change waits there, so this one counts. Its agent knows the way.
    let (id, plan) = learning.by_hand(0);
    assert!(plan.launch.delivered_prompt().unwrap().contains("npm test"));
    assert_eq!(command(&learning), "npm test");
    learning.ran_a_command(&id);
    learning
        .run
        .answer(&plan.session_id, &id, PlaybookStepVerdict::Waiting);
    learning.pass();
    assert_eq!(learning.trial().state, State::Helping);
    assert_eq!(command(&learning), "npm test");
    learning.helper().unwrap();
    // It is refused while the helper works.
    let step = learning.step_id(0);
    let again =
        json!({"projectId": learning.run.project, "taskId": "pr-task", "milestoneId": step});
    let refused = learning.run.runtime.handle("playbook.tryStep", again);
    assert!(matches!(refused, Err(CoreError::InvalidParams(_))));
    learning.submit(json!({"missing": "Nothing better was found."}));
    assert_eq!(command(&learning), "npm test");

    let (id, plan) = learning.by_hand(0);
    learning.ran_a_command(&id);
    learning
        .run
        .answer(&plan.session_id, &id, PlaybookStepVerdict::Waiting);
    learning.pass();
    learning.helper().unwrap();
    let saved = learning.submit(json!({"way": way("npm run quick")}));
    assert_eq!(saved["status"], "saved");
    assert_eq!(command(&learning), "npm run quick");
    assert!(!learning.trial().by_hand);
}

#[test]
fn a_trial_elsewhere_is_repeated_with_the_way_and_moves_nothing() {
    let mut learning = Learning::new();
    learning.set(1, false).unwrap();
    let (id, _) = learning.by_hand(1);
    learning
        .run
        .runtime
        .fail_playbook_evaluation_launch(&id)
        .unwrap();
    learning.pass();
    let trial = learning.trial_of(1);
    assert_eq!((trial.state, trial.technical), (State::Helping, true));
    // The change does not wait for this.
    assert!(learning.is_asked());
    learning.helper().unwrap();
    learning.submit(json!({"way": way("npm test")}));
    let trial = learning.trial_of(1);
    assert_eq!((trial.state, trial.runs.len()), (State::Running, 2));
    let plan = learning.requested();
    assert!(plan.launch.delivered_prompt().unwrap().contains("npm test"));
    let id = trial.runs[1].clone();
    learning
        .run
        .answer(&plan.session_id, &id, PlaybookStepVerdict::Passed);
    learning.pass();
    // It was off, and is again. What it learnt stays.
    let trial = learning.trial_of(1);
    assert_eq!((trial.state, trial.by_hand), (State::Off, false));
    assert!(trial.way.is_some());
    assert!(
        learning
            .run
            .runtime
            .store
            .playbook_step_progress()
            .is_empty()
    );
}

#[test]
fn a_trial_that_counts_and_breaks_is_asked_again_once_it_has_a_way() {
    let mut learning = Learning::new();
    let (id, _) = learning.by_hand(0);
    learning
        .run
        .runtime
        .fail_playbook_evaluation_launch(&id)
        .unwrap();
    learning.pass();
    assert_eq!(learning.trial().state, State::Helping);
    assert!(!learning.is_asked());
    learning.helper().unwrap();
    learning.submit(json!({"way": way("npm test")}));
    learning.pass();
    assert_eq!(learning.trial().state, State::Running);
    let second = learning.check_answers(PlaybookStepVerdict::Passed);
    let trial = learning.trial();
    assert_eq!(trial.runs, [id, second]);
    assert!(trial.way.is_some());
}

#[test]
fn a_run_says_which_action_its_helper_learns() {
    let mut learning = Learning::new();
    learning.run.runtime.keep_run_history(true);
    learning.edit(|step| {
        step.on_yes_actions = vec![termloop_domain::PlaybookStepAction::PullRequest(
            termloop_domain::PlaybookPullRequestAction {
                job_id: None,
                name: "Write the missing tests".into(),
                team_agent_id: "writer".into(),
                instructions: "Write them.".into(),
                waits: false,
            },
        )];
    });
    let step = learning.step_id(0);
    let playbook = learning
        .run
        .runtime
        .store
        .playbook_for_project(&learning.run.project);
    let title = playbook.unwrap().milestones[0].title.clone();
    let action = PlaybookStepTrialAction {
        answer: PlaybookStepAnswer::Yes,
        kind: PlaybookStepActionKind::PullRequest,
    };
    let now = learning.now();
    let runtime = &mut learning.run.runtime;
    for (id, action) in [("action", Some(action)), ("answer", None)] {
        let help = termloop_domain::StepHelpRecord {
            id: id.into(),
            project_id: learning.run.project.clone(),
            milestone_id: step.clone(),
            milestone_title: title.clone(),
            action,
            run_id: "run".into(),
            started_at_epoch_ms: now,
            finished_at_epoch_ms: Some(now),
            state: StepHelpState::Failed,
            detail: None,
            commands: None,
        };
        runtime
            .store
            .keep_step_help(&runtime.write_authority, help, None)
            .unwrap();
    }
    let mut run = |id: &str| {
        let params = json!({"projectId": learning.run.project, "kind": "stepHelp", "id": id});
        runtime.handle("agentRun.get", params).unwrap()["run"].clone()
    };
    let of_action = run("action");
    assert_eq!(of_action["title"], "Write the missing tests");
    assert_eq!(of_action["actionName"], "Write the missing tests");
    assert_eq!(of_action["stepTitle"], json!(title));
    let of_answer = run("answer");
    assert_eq!(of_answer["title"], json!(title));
    assert!(of_answer.get("actionName").is_none());
}
