//! The first pull request an action opens is its trial.

use termloop_domain::{PlaybookStepTrial, PlaybookStepTrialState as State};

use super::*;
use crate::runtime::step_trials::tests::{HELPER, containers, helper_starts, submits, way};
use crate::session_launch::AgentMcpRole;

impl Flow {
    fn trial(&self) -> PlaybookStepTrial {
        let run = &self.working.run;
        let playbook = run.runtime.store.playbook_for_project(&run.project);
        let trials = &playbook.unwrap().milestones[0].trials;
        let trial = trials.iter().find(|trial| trial.action.is_some());
        trial.unwrap().clone()
    }

    fn look(&mut self) {
        let now = self.now;
        self.runtime().advance_step_trials(now);
    }

    fn helper(&mut self) -> bool {
        self.working.sweep();
        let now = self.now;
        let Some((run_id, plan)) = helper_starts(self.runtime(), now) else {
            return false;
        };
        let role = AgentMcpRole::StepHelper { run_id };
        self.working.run.register_as(&plan.session_id, role, HELPER);
        true
    }
}

fn answered_no() -> Flow {
    let mut flow = Flow::new();
    let root = flow.working.run.root.clone();
    containers(flow.runtime(), &root);
    flow.act_on_no(true);
    flow.look();
    assert_eq!(flow.trial().state, State::Open);
    flow.no(TASK);
    flow
}

#[test]
fn what_a_pull_requests_agent_learnt_reaches_the_next_one() {
    let mut flow = answered_no();
    let run_id = flow.agent_starts();
    flow.look();
    assert_eq!(flow.trial().state, State::Running);
    let container = flow.runtime().run_container_of(TOKEN).unwrap();
    let output = crate::RunCommandOutput {
        exit_code: Some(0),
        timed_out: false,
        output: String::new(),
        output_bytes_left_out: 0,
        commands_left: 1,
        seconds_left: 1,
    };
    flow.runtime().note_run_command(&container, &output);
    assert!(
        flow.working
            .run
            .runtime
            .agent_work
            .runs
            .contains_key(&run_id)
    );
    assert_eq!(flow.working.submit(pushed(Ok(9)))["status"], "pushed");
    flow.advance();
    flow.look();
    let trial = flow.trial();
    assert_eq!((trial.state, trial.technical), (State::Helping, false));
    assert!(flow.helper());
    assert_eq!(
        submits(flow.runtime(), json!({"way": way("npm test")}))["status"],
        "saved"
    );
    assert_eq!(flow.trial().state, State::Done);
    // What it opened is not opened again.
    flow.advance();
    assert_eq!(flow.work().len(), 1);
    let origin = flow.work()[0].origin.clone().unwrap();
    let project = flow.working.run.project.clone();
    let told = flow.runtime().way_of_work(&project, &origin).unwrap();
    assert_eq!(told.way.commands[0].command, "npm test");
}

#[test]
fn work_that_pushed_nothing_runs_again_and_what_was_pushed_never_does() {
    let mut flow = answered_no();
    for round in 1..=3 {
        let run_id = flow.agent_starts();
        flow.look();
        flow.runtime().fail_agent_work_launch(&run_id);
        flow.advance();
        flow.look();
        let trial = flow.trial();
        assert_eq!(trial.runs.len(), round);
        if round == 3 {
            assert_eq!(trial.state, State::Failed);
            assert!(!flow.helper());
            break;
        }
        assert_eq!((trial.state, trial.technical), (State::Helping, true));
        assert!(flow.helper());
        let saved = submits(flow.runtime(), json!({"way": way("npm test")}));
        assert_eq!(saved["status"], "saved");
        assert_eq!(flow.trial().state, State::Running);
    }
    assert_eq!(flow.work().len(), 3);

    let mut flow = answered_no();
    flow.agent_starts();
    flow.look();
    flow.working.submit(pushed(Err("Not allowed")));
    flow.advance();
    flow.look();
    // The branch is there, so only a person goes on.
    assert_eq!(flow.trial().state, State::Failed);
    assert!(!flow.helper());
    flow.advance();
    assert_eq!(flow.work().len(), 1);
}

#[test]
fn a_trial_by_hand_gets_its_helper_and_never_pushes_twice() {
    let mut flow = answered_no();
    let project = flow.working.run.project.clone();
    let playbook = flow.runtime().store.playbook_for_project(&project);
    let step = playbook.unwrap().milestones[0].id.clone();
    let params = json!({
        "projectId": project, "taskId": TASK, "milestoneId": step,
        "answer": "no", "kind": "pullRequest",
    });
    // The step's own one is over first.
    let run_id = flow.agent_starts();
    flow.look();
    let refused = flow.runtime().handle("playbook.tryAction", params.clone());
    assert!(matches!(refused, Err(crate::CoreError::InvalidParams(_))));
    flow.runtime().fail_agent_work_launch(&run_id);
    flow.advance();
    flow.look();
    // Its helper is at work, too.
    assert_eq!(flow.trial().state, State::Helping);
    let refused = flow.runtime().handle("playbook.tryAction", params.clone());
    assert!(matches!(refused, Err(crate::CoreError::InvalidParams(_))));
    assert!(flow.helper());
    let missing = json!({"missing": "The agent needs a database."});
    submits(flow.runtime(), missing);
    assert_eq!(flow.trial().state, State::Failed);

    flow.runtime().handle("playbook.tryAction", params).unwrap();
    assert!(flow.trial().by_hand);
    let works = flow.work().len();
    flow.advance();
    assert_eq!(flow.work().len(), works + 1);
    let run_id = flow.agent_starts();
    flow.runtime().fail_agent_work_launch(&run_id);
    flow.advance();
    flow.look();
    assert_eq!(flow.trial().state, State::Helping);
    assert!(flow.helper());
    submits(flow.runtime(), json!({"way": way("npm test")}));
    let trial = flow.trial();
    assert_eq!(trial.state, State::Done);
    assert!(trial.way.is_some());
    flow.advance();
    assert_eq!(flow.work().len(), works + 1);
}
