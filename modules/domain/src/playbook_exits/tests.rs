use super::*;
use crate::{PlaybookGateKind, PlaybookStepEvaluator};

const MAX: u32 = PLAYBOOK_STEP_ENTRIES_DEFAULT;

pub(crate) fn step(id: &str, on_yes: PlaybookYesExit, on_no: PlaybookNoExit) -> PlaybookMilestone {
    PlaybookMilestone {
        id: id.into(),
        title: format!("{id} title"),
        gate: PlaybookGateKind::Automatic,
        routine_id: format!("routine-{id}"),
        retry_delay_seconds: 60,
        approver: None,
        deterministic_check: None,
        agent_report: Default::default(),
        rewind: None,
        restart_on_new_pull_request: false,
        keep_watching: false,
        evaluator_models: None,
        team_agent_id: None,
        fixer_team_agent_id: None,
        fixer_job: None,
        active_hours: None,
        steward_delivery: Default::default(),
        on_enter: None,
        check_id: None,
        on_yes,
        on_no,
        on_yes_actions: Vec::new(),
        on_no_actions: Vec::new(),
        trials: Vec::new(),
    }
}

fn yes_to(id: &str) -> PlaybookYesExit {
    PlaybookYesExit::GoTo {
        milestone_id: id.into(),
    }
}

fn no_to(id: &str) -> PlaybookNoExit {
    PlaybookNoExit::GoTo {
        milestone_id: id.into(),
    }
}

/// build, review (no: back to build), security (yes: done, no: stop).
fn branching() -> Vec<PlaybookMilestone> {
    vec![
        step("build", PlaybookYesExit::Next, PlaybookNoExit::Stay),
        step("review", PlaybookYesExit::Next, no_to("build")),
        step("security", PlaybookYesExit::Done, PlaybookNoExit::Stop),
    ]
}

pub(crate) fn answer(
    steps: &[PlaybookMilestone],
    index: usize,
    verdict: PlaybookStepVerdict,
) -> PlaybookStepProgress {
    PlaybookStepProgress {
        task_id: "task".into(),
        milestone_id: steps[index].id.clone(),
        routine_id: steps[index].routine_id.clone(),
        verdict,
        evidence: "seen".into(),
        decided_at_epoch_ms: 1,
        next_attempt_at_epoch_ms: None,
        evaluator: PlaybookStepEvaluator::Routine,
        deterministic_fallback: None,
        rewind_count: 0,
        pull_request_number: None,
        due_at_epoch_ms: None,
        steward_request: None,
        steward_request_count: 0,
        waiting_on: None,
        waiting_since_epoch_ms: None,
        on_enter_sent_at_epoch_ms: None,
        backoff_delay_ms: None,
        reviewed_head_oid: None,
        hand_decision: None,
        reading_only: false,
        answered_for: None,
        technical_error: None,
    }
}

/// A Task walking `steps`, with its answers as the store would hold them.
struct Walk {
    steps: Vec<PlaybookMilestone>,
    route: PlaybookTaskRoute,
    answers: Vec<PlaybookStepProgress>,
}

impl Walk {
    fn new(steps: Vec<PlaybookMilestone>) -> Self {
        Self {
            route: PlaybookTaskRoute::in_order("task", &steps, 0),
            steps,
            answers: Vec::new(),
        }
    }

    fn position(&self) -> PlaybookPosition {
        playbook_task_position(
            &self.steps,
            &self.answers.iter().collect::<Vec<_>>(),
            Some(&self.route),
        )
    }

    fn record(&mut self, index: usize, verdict: PlaybookStepVerdict) {
        let id = self.steps[index].id.clone();
        self.answers.retain(|answer| answer.milestone_id != id);
        self.answers.push(answer(&self.steps, index, verdict));
    }

    fn say(&mut self, reply: PlaybookStepAnswer) -> Option<PlaybookExitTaken> {
        let PlaybookPosition::At(index) = self.position() else {
            panic!("the Task stands at no step");
        };
        self.record(
            index,
            match reply {
                PlaybookStepAnswer::Yes => PlaybookStepVerdict::Passed,
                PlaybookStepAnswer::No => PlaybookStepVerdict::Blocked,
            },
        );
        let moved = self
            .route
            .leave(&self.steps, index, reply, "because", MAX, 5)?;
        assert!(moved.route.is_valid());
        assert!(moved.taken.is_valid());
        self.answers
            .retain(|answer| !moved.retired.contains(&answer.milestone_id));
        self.route = moved.route;
        Some(moved.taken)
    }
}

use PlaybookStepAnswer::{No, Yes};

#[test]
fn default_exits_walk_exactly_like_the_derived_position() {
    let steps = vec![
        step("a", PlaybookYesExit::Next, PlaybookNoExit::Stay),
        step("b", PlaybookYesExit::Next, PlaybookNoExit::Stay),
    ];
    let mut walk = Walk::new(steps);
    loop {
        let refs = walk.answers.iter().collect::<Vec<_>>();
        assert_eq!(walk.position(), pipeline_position(&walk.steps, &refs));
        if walk.position() == PlaybookPosition::Done {
            break;
        }
        assert_eq!(walk.say(No), None);
        walk.say(Yes).unwrap();
    }
}

#[test]
fn a_no_goes_back_and_every_reopened_step_is_judged_again() {
    let mut walk = Walk::new(branching());
    walk.say(Yes).unwrap();
    let taken = walk.say(No).unwrap();
    assert_eq!(taken.to, PlaybookExitEnd::Step);
    assert_eq!(taken.to_milestone_id.as_deref(), Some("build"));
    assert_eq!(walk.position(), PlaybookPosition::At(0));
    // The answer that sent the Task back stays; the entered step has none.
    assert_eq!(walk.answers.len(), 1);
    assert_eq!(walk.answers[0].milestone_id, "review");
    walk.say(Yes).unwrap();
    // Reaching review again asks it again, whatever it said before.
    assert_eq!(walk.position(), PlaybookPosition::At(1));
    assert!(walk.answers.iter().all(|a| a.milestone_id != "review"));
    walk.say(Yes).unwrap();
    assert_eq!(walk.say(Yes).unwrap().to, PlaybookExitEnd::Done);
    assert_eq!(walk.position(), PlaybookPosition::Done);
}

#[test]
fn a_no_can_stop_the_walk() {
    let mut walk = Walk::new(branching());
    walk.say(Yes).unwrap();
    walk.say(Yes).unwrap();
    let taken = walk.say(No).unwrap();
    assert_eq!(taken.stop_reason, Some(PlaybookStopReason::StepAnsweredNo));
    assert_eq!(walk.position(), PlaybookPosition::Stopped);
    assert_eq!(walk.route.stopped_on.as_deref(), Some("because"));
}

#[test]
fn exits_enter_the_same_step_only_as_often_as_allowed() {
    let mut walk = Walk::new(branching());
    let last = loop {
        walk.say(Yes).unwrap();
        if walk.position() == PlaybookPosition::Stopped {
            break walk.route.last_exit.clone().unwrap();
        }
        walk.say(No).unwrap();
    };
    assert_eq!(walk.route.entries_of("review"), MAX);
    assert_eq!(walk.route.entries_of("build"), MAX);
    assert_eq!(
        last.stop_reason,
        Some(PlaybookStopReason::StepEntryLimitReached)
    );
    assert_eq!(last.to_milestone_id.as_deref(), Some("review"));
}

#[test]
fn an_answer_taken_back_returns_the_task_without_spending_entries() {
    let mut walk = Walk::new(branching());
    walk.say(Yes).unwrap();
    walk.say(Yes).unwrap();
    let entries = walk.route.entries.clone();
    for _ in 0..5 {
        // A new commit takes both agent answers back.
        walk.record(0, PlaybookStepVerdict::Waiting);
        walk.record(1, PlaybookStepVerdict::Waiting);
        assert_eq!(walk.position(), PlaybookPosition::At(0));
        walk.say(Yes).unwrap();
        assert_eq!(walk.position(), PlaybookPosition::At(1));
        walk.say(Yes).unwrap();
        assert_eq!(walk.position(), PlaybookPosition::At(2));
    }
    assert_eq!(walk.route.entries, entries);
}

#[test]
fn a_no_answer_about_a_replaced_commit_is_asked_again() {
    let steps = vec![
        step("check", yes_to("ship"), no_to("audit")),
        step("audit", PlaybookYesExit::Next, PlaybookNoExit::Stop),
        step("ship", PlaybookYesExit::Next, PlaybookNoExit::Stay),
    ];
    let mut walk = Walk::new(steps);
    walk.say(No).unwrap();
    assert_eq!(walk.position(), PlaybookPosition::At(1));
    walk.record(0, PlaybookStepVerdict::Waiting);
    assert_eq!(walk.position(), PlaybookPosition::At(0));
    // The other answer now leads elsewhere and drops the detour.
    walk.say(Yes).unwrap();
    assert_eq!(walk.position(), PlaybookPosition::At(2));
    walk.say(Yes).unwrap();
    assert_eq!(walk.position(), PlaybookPosition::Done);
}

#[test]
fn a_send_back_takes_back_the_entries_it_reopens() {
    let mut walk = Walk::new(branching());
    walk.say(Yes).unwrap();
    walk.say(Yes).unwrap();
    walk.route = walk.route.sent_back("security", "build");
    walk.answers.clear();
    assert_eq!(walk.position(), PlaybookPosition::At(0));
    assert!(walk.route.entries.is_empty());
    assert!(walk.route.is_valid());
}

#[test]
fn a_changed_playbook_keeps_the_task_on_its_path() {
    let old = branching();
    let mut walk = Walk::new(old.clone());
    walk.say(Yes).unwrap();
    // Review is gone: the Task goes on to the next step still there.
    let next = vec![old[0].clone(), old[2].clone()];
    let route = walk
        .route
        .after_update(&old, &next, PlaybookPosition::At(1));
    assert_eq!(route.entries_of("review"), 0);
    let refs = walk.answers.iter().collect::<Vec<_>>();
    assert_eq!(
        playbook_task_position(&next, &refs, Some(&route)),
        PlaybookPosition::At(1)
    );
    // Nothing follows it: the Task is asked its last step again, not done.
    let next = vec![old[0].clone()];
    let route = walk
        .route
        .after_update(&old, &next, PlaybookPosition::At(1));
    assert_eq!(
        playbook_task_position(&next, &refs, Some(&route)),
        PlaybookPosition::At(0)
    );
    // Another pipeline altogether: walked from its first step, unless done.
    let other = vec![step("x", PlaybookYesExit::Next, PlaybookNoExit::Stay)];
    let route = walk
        .route
        .after_update(&old, &other, PlaybookPosition::At(1));
    assert_eq!(
        playbook_task_position(&other, &[], Some(&route)),
        PlaybookPosition::At(0)
    );
    let route = walk
        .route
        .after_update(&old, &other, PlaybookPosition::Done);
    assert_eq!(
        playbook_task_position(&other, &[], Some(&route)),
        PlaybookPosition::Done
    );
}

#[test]
fn each_exit_problem_names_its_step() {
    let problem = |steps: &[PlaybookMilestone]| {
        let problem = playbook_exit_problem(steps).unwrap();
        (problem.kind, problem.milestone_id, problem.answer)
    };
    let next = PlaybookYesExit::Next;
    let stay = PlaybookNoExit::Stay;
    assert_eq!(playbook_exit_problem(&branching()), None);
    assert_eq!(playbook_exit_problem(&[]), None);
    assert_eq!(
        problem(&[step("a", next.clone(), no_to("gone"))]),
        (PlaybookExitProblemKind::UnknownStep, "a".into(), Some(No))
    );
    assert_eq!(
        problem(&[step("a", yes_to("a"), stay.clone())]),
        (PlaybookExitProblemKind::SameStep, "a".into(), Some(Yes))
    );
    assert_eq!(
        problem(&[
            step("a", PlaybookYesExit::Done, stay.clone()),
            step("b", next.clone(), stay.clone()),
        ]),
        (PlaybookExitProblemKind::Unreachable, "b".into(), None)
    );
    assert_eq!(
        problem(&[
            step("a", next.clone(), no_to("c")),
            step("b", PlaybookYesExit::Done, stay.clone()),
            step("c", yes_to("d"), PlaybookNoExit::Stop),
            step("d", yes_to("c"), stay),
        ]),
        (PlaybookExitProblemKind::NeverDone, "c".into(), None)
    );
    let problem = playbook_exit_problem(&[step("a", next, no_to("a"))]).unwrap();
    assert_eq!(
        problem.to_string(),
        "onNo of step \"a title\" goes to itself"
    );
}
