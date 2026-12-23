use serde_json::{Value, json};
use termloop_domain::{
    PlaybookExitProblemKind, PlaybookPosition, PlaybookStepAnswer, PlaybookStepVerdict,
    PlaybookWaitingOn, PlaybookWaitingOnKind,
};
use termloop_store::{Store, issue_core_write_authority_for_composition};
use termloop_terminal::TerminalService;

use crate::companion_integrations::playbook_runtime::StewardStepVerdict;
use crate::companion_integrations::playbook_runtime::tests::{
    HEAD_A, HEAD_B, import_pull_request_task, pipeline_runtime, refresh_pull_request_seven,
};
use crate::{CoreError, CoreRuntime};
use PlaybookStepVerdict::{Blocked, Passed, Waiting};

const NOW: u64 = 1_000_000;
const DAY_MS: u64 = 86_400_000;

pub(crate) struct Walk {
    pub(crate) runtime: CoreRuntime,
    pub(crate) root: std::path::PathBuf,
    pub(crate) project: String,
    pub(crate) now: u64,
}

impl Drop for Walk {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).ok();
    }
}

pub(crate) fn step(id: &str, exits: Value) -> Value {
    let mut step = json!({
        "id": id, "title": format!("{id} step"), "gate": "automatic",
        "completeWhen": format!("{id} is right."),
        "whileWaiting": {"mode": "off", "instructions": ""},
        "retryDelaySeconds": 600, "approver": null, "deterministicCheck": null,
    });
    for (name, exit) in exits.as_object().unwrap() {
        step[name] = exit.clone();
    }
    step
}

fn routine_ids() -> Vec<String> {
    (0..8).map(|_| uuid::Uuid::new_v4().to_string()).collect()
}

fn go_to(id: &str) -> Value {
    json!({"kind": "goTo", "milestoneId": id})
}

/// review -> verify (no: back to review) -> risk (no: stop, yes: done)
fn branching() -> Value {
    json!([
        step("review", json!({})),
        step("verify", json!({"onNo": go_to("review")})),
        step(
            "risk",
            json!({"onYes": {"kind": "done"}, "onNo": {"kind": "stop"}})
        ),
    ])
}

impl Walk {
    /// Pull request 7 at `HEAD_A` is the only open Task.
    pub(crate) fn new(milestones: Value) -> Self {
        let (mut runtime, root, project) = pipeline_runtime();
        for task in ["task-1", "task-2"] {
            runtime
                .store
                .set_task_status(
                    &runtime.write_authority,
                    task,
                    termloop_domain::TaskStatus::Closed,
                    2,
                )
                .unwrap();
        }
        import_pull_request_task(&mut runtime, &root, &project, Some(HEAD_A));
        let mut walk = Self {
            runtime,
            root,
            project,
            now: termloop_platform::current_epoch_ms(),
        };
        walk.save(milestones, json!({})).unwrap();
        walk
    }

    fn draft(&self, milestones: Value, more: Value) -> Value {
        let mut draft = json!({
            "projectId": self.project,
            "activePipelineName": "Branching",
            "milestones": milestones,
            "savedPipelines": [],
            "expectedPlaybookRevision": self.runtime.store
                .playbook_for_project(&self.project).unwrap().revision,
            "expectedRevision": self.runtime.state_revision(),
        });
        for (name, value) in more.as_object().unwrap() {
            draft[name] = value.clone();
        }
        draft
    }

    pub(crate) fn save(&mut self, milestones: Value, more: Value) -> Result<Value, CoreError> {
        let draft = self.draft(milestones, more);
        self.runtime.update_playbook(draft, routine_ids(), NOW)
    }

    fn answer_as(
        &mut self,
        verdict: PlaybookStepVerdict,
        waiting_on: Option<PlaybookWaitingOn>,
    ) -> Value {
        self.now += DAY_MS;
        let id = format!("check-{}", self.now);
        let claim = self
            .runtime
            .claim_next_playbook_step_or_idle(&self.project, id.clone(), self.now)
            .unwrap();
        let capability = claim.capability.expect("a step is due");
        self.runtime
            .report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id: "pr-task".into(),
                    verdict,
                    evidence: "What was seen.".into(),
                    due_in_seconds: None,
                    waiting_on,
                }],
                format!("report-{id}"),
                self.now + 1,
            )
            .unwrap()
    }

    pub(crate) fn answer(&mut self, verdict: PlaybookStepVerdict) -> Value {
        self.answer_as(verdict, None)
    }

    pub(crate) fn position(&self) -> PlaybookPosition {
        self.runtime.task_playbook_position("pr-task").unwrap().0
    }

    pub(crate) fn view(&self) -> Value {
        self.runtime
            .playbook_runtime(json!({"projectId": self.project}))
            .unwrap()
    }

    pub(crate) fn entries(&self, step: &str) -> u32 {
        self.runtime
            .store
            .playbook_task_route("pr-task")
            .map_or(0, |route| route.entries_of(step))
    }

    pub(crate) fn move_by_hand(&mut self, passed: u64) -> Value {
        let playbook = self
            .runtime
            .store
            .playbook_for_project(&self.project)
            .unwrap()
            .revision;
        let revision = self.runtime.state_revision();
        self.now += DAY_MS;
        self.runtime
            .set_task_playbook_position(
                &self.project,
                "pr-task",
                passed,
                playbook,
                revision,
                self.now,
            )
            .unwrap()
    }

    pub(crate) fn push(&mut self, head: &str) {
        self.now += DAY_MS;
        refresh_pull_request_seven(&mut self.runtime, &self.root, Some(head), 2_000, self.now);
    }

    pub(crate) fn state(&self) -> String {
        std::fs::read_to_string(self.root.join("state.json")).unwrap()
    }
}

#[test]
fn a_no_goes_back_and_the_step_it_enters_is_judged_again() {
    let mut walk = Walk::new(branching());
    let passed = walk.answer(Passed);
    assert_eq!(passed["exitTaken"]["toMilestoneId"], "verify");
    let back = walk.answer(Blocked);
    assert_eq!(back["exitTaken"]["answer"], "no");
    assert_eq!(back["exitTaken"]["to"], "step");
    assert_eq!(back["exitTaken"]["toMilestoneId"], "review");
    assert_eq!(walk.position(), PlaybookPosition::At(0));
    let view = walk.view();
    assert_eq!(view["steps"][0]["waitingTaskIds"], json!(["pr-task"]));
    assert!(view.get("stoppedTasks").is_none());
    assert_eq!(view["taskRoutes"][0]["path"], json!(["review"]));
    let exit = serde_json::from_value(back["exitTaken"].clone()).unwrap();
    assert_eq!(
        super::exit_line(&exit),
        "Moved to “review step” because “verify step” answered no."
    );
    // The earlier pass does not count: the step is claimed again.
    walk.answer(Passed);
    assert_eq!(walk.position(), PlaybookPosition::At(1));
    walk.answer(Passed);
    walk.answer(Passed);
    assert_eq!(walk.position(), PlaybookPosition::Done);
    assert_eq!(walk.view()["doneTaskIds"], json!(["pr-task"]));
}

#[test]
fn a_no_can_stop_the_task_until_a_person_moves_it() {
    let mut walk = Walk::new(branching());
    walk.answer(Passed);
    walk.answer(Passed);
    walk.answer(Blocked);
    assert_eq!(walk.position(), PlaybookPosition::Stopped);
    let view = walk.view();
    let stopped = &view["stoppedTasks"][0];
    assert_eq!(stopped["taskId"], "pr-task");
    assert_eq!(stopped["milestoneId"], "risk");
    assert_eq!(stopped["reason"], "stepAnsweredNo");
    assert_eq!(stopped["evidence"], "What was seen.");
    assert_eq!(view["doneTaskIds"], json!([]));
    assert!(
        view["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|step| step["waitingTaskIds"] == json!([]))
    );
    // Nothing is claimed for it, not even after a new commit.
    walk.push(HEAD_B);
    let claim = walk
        .runtime
        .claim_next_playbook_step_or_idle(&walk.project, "idle".into(), walk.now + DAY_MS)
        .unwrap();
    assert!(claim.capability.is_none());
    assert_eq!(walk.position(), PlaybookPosition::Stopped);
    // The timeline names the exit.
    let timeline = walk
        .runtime
        .playbook_task_timeline(json!({"projectId": walk.project, "taskId": "pr-task"}))
        .unwrap();
    let exit = timeline["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["kind"] == "exit")
        .unwrap();
    assert_eq!(exit["exit"]["stopReason"], "stepAnsweredNo");

    let moved = walk.move_by_hand(1);
    assert_eq!(moved["stepEntriesReset"], true);
    assert_eq!(walk.position(), PlaybookPosition::At(1));
    assert!(walk.view().get("stoppedTasks").is_none());
    walk.answer(Passed);
    assert_eq!(walk.position(), PlaybookPosition::At(2));
}

#[test]
fn a_loop_ends_at_the_entry_limit_and_manual_moves_do_not_count() {
    let mut walk = Walk::new(branching());
    walk.save(branching(), json!({"maxStepEntries": 2}))
        .unwrap();
    walk.answer(Passed);
    walk.answer(Blocked);
    walk.answer(Passed);
    assert_eq!((walk.entries("review"), walk.entries("verify")), (1, 2));
    // A move by hand spends nothing and forgets nothing.
    let moved = walk.move_by_hand(0);
    assert!(moved.get("stepEntriesReset").is_none());
    assert_eq!((walk.entries("review"), walk.entries("verify")), (1, 2));
    let limited = walk.answer(Passed);
    assert_eq!(limited["exitTaken"]["to"], "stopped");
    assert_eq!(limited["exitTaken"]["stopReason"], "stepEntryLimitReached");
    let view = walk.view();
    let stopped = &view["stoppedTasks"][0];
    assert_eq!(stopped["reason"], "stepEntryLimitReached");
    assert_eq!(stopped["milestoneId"], "review");
    assert_eq!(stopped["limitedMilestoneId"], "verify");
    // The person's move starts a new count.
    assert_eq!(walk.move_by_hand(1)["stepEntriesReset"], true);
    assert_eq!(walk.entries("verify"), 0);
}

#[test]
fn what_nobody_answered_is_not_a_no() {
    let mut walk = Walk::new(branching());
    walk.answer(Passed);
    let blocked = walk.answer_as(
        Blocked,
        Some(PlaybookWaitingOn {
            kind: PlaybookWaitingOnKind::Connector,
            reference: Some("github".into()),
            watch_id: None,
        }),
    );
    assert!(blocked.get("exitTaken").is_none());
    assert_eq!(walk.position(), PlaybookPosition::At(1));
    assert!(walk.answer(Waiting).get("exitTaken").is_none());
    assert_eq!(walk.position(), PlaybookPosition::At(1));
    // An evaluator that never reported.
    walk.now += DAY_MS;
    let claim = walk
        .runtime
        .claim_next_playbook_step_or_idle(&walk.project, "silent".into(), walk.now)
        .unwrap();
    let result = walk
        .runtime
        .block_unanswered_playbook_step(
            &claim.capability.unwrap(),
            StewardStepVerdict {
                task_id: "pr-task".into(),
                verdict: Blocked,
                evidence: "The evaluator ended without an answer.".into(),
                due_in_seconds: None,
                waiting_on: None,
            },
            "silent-report".into(),
            walk.now + 1,
        )
        .unwrap();
    assert!(result.get("exitTaken").is_none());
    assert_eq!(walk.position(), PlaybookPosition::At(1));
}

#[test]
fn a_new_commit_asks_every_step_on_the_path_again_and_spends_no_entry() {
    // A no can lead forward: the answer it was left on is bound to its commit
    // like a pass.
    let forward = json!([
        step(
            "docs-only",
            json!({"onYes": {"kind": "done"}, "onNo": go_to("review")})
        ),
        step("review", json!({})),
    ]);
    let mut walk = Walk::new(forward);
    walk.answer(Blocked);
    assert_eq!(walk.position(), PlaybookPosition::At(1));
    assert_eq!(walk.entries("review"), 1);
    walk.push(HEAD_B);
    assert_eq!(walk.position(), PlaybookPosition::At(0));
    let evidence = &walk.view()["steps"][0]["progress"][0]["evidence"];
    assert!(
        evidence
            .as_str()
            .unwrap()
            .starts_with("Answered no at aaaaaaa")
    );
    walk.answer(Blocked);
    assert_eq!(walk.position(), PlaybookPosition::At(1));
    assert_eq!(walk.entries("review"), 1);
    // The other answer takes the other exit.
    walk.push(HEAD_A);
    walk.answer(Passed);
    assert_eq!(walk.position(), PlaybookPosition::Done);
}

#[test]
fn a_changed_playbook_moves_only_tasks_whose_step_is_gone() {
    let mut walk = Walk::new(branching());
    walk.answer(Passed);
    walk.answer(Passed);
    assert_eq!(walk.position(), PlaybookPosition::At(2));
    // Kept steps, other exits: the Task stays.
    let mut steps = branching();
    steps[2]["onNo"] = go_to("review");
    walk.save(steps.clone(), json!({})).unwrap();
    assert_eq!(walk.position(), PlaybookPosition::At(2));
    assert_eq!(walk.entries("verify"), 1);
    // Its step is gone: it is judged again at the last one on its path.
    steps.as_array_mut().unwrap().remove(2);
    walk.save(steps, json!({})).unwrap();
    assert_eq!(walk.position(), PlaybookPosition::At(1));
    assert_eq!(walk.entries("risk"), 0);
    assert_eq!(walk.view()["doneTaskIds"], json!([]));
    walk.answer(Passed);
    assert_eq!(walk.position(), PlaybookPosition::Done);
}

#[test]
fn exits_that_cannot_be_walked_are_refused_and_name_the_step() {
    use PlaybookExitProblemKind::{NeverDone, SameStep, UnknownStep, Unreachable};
    let mut walk = Walk::new(branching());
    let before = walk.state();
    let a = |exits| step("a", exits);
    let b = |exits| step("b", exits);
    for (milestones, kind, named, answer) in [
        (
            json!([a(json!({"onNo": go_to("gone")})), b(json!({}))]),
            UnknownStep,
            "a",
            Some(PlaybookStepAnswer::No),
        ),
        (
            json!([a(json!({"onYes": go_to("a")})), b(json!({}))]),
            SameStep,
            "a",
            Some(PlaybookStepAnswer::Yes),
        ),
        (
            json!([a(json!({"onYes": {"kind": "done"}})), b(json!({}))]),
            Unreachable,
            "b",
            None,
        ),
        (
            json!([a(json!({})), b(json!({"onYes": go_to("a")}))]),
            NeverDone,
            "a",
            None,
        ),
    ] {
        // The active steps and a kept pipeline are held to the same rules.
        let saved = json!({"savedPipelines": [{"name": "Kept", "milestones": milestones}]});
        for refused in [
            walk.save(milestones.clone(), json!({})),
            walk.save(branching(), saved),
        ] {
            let Err(CoreError::PlaybookExitInvalid(problem)) = refused else {
                panic!("{kind:?} is refused with its own error");
            };
            assert_eq!(problem.kind, kind);
            assert_eq!(problem.milestone_id, named);
            assert_eq!(problem.answer, answer);
            assert!(problem.to_string().contains(&format!("\"{named} step\"")));
        }
    }
    for limit in [0, 11] {
        assert!(matches!(
            walk.save(branching(), json!({"maxStepEntries": limit})),
            Err(CoreError::InvalidParams(message)) if message.contains("maxStepEntries")
        ));
    }
    assert_eq!(walk.state(), before, "a refused save changes nothing");
}

#[test]
fn saving_exits_keeps_revisions_repeats_and_round_trips() {
    let mut walk = Walk::new(branching());
    let saved = walk
        .save(branching(), json!({"maxStepEntries": 5}))
        .unwrap();
    let playbook = &saved["playbook"];
    assert_eq!(playbook["maxStepEntries"], 5);
    assert_eq!(playbook["milestones"][1]["onNo"], go_to("review"));
    assert_eq!(playbook["milestones"][2]["onYes"], json!({"kind": "done"}));
    assert!(playbook["milestones"][0].get("onYes").is_none());
    // A client that does not know the limit keeps it; the same document again
    // changes nothing.
    let revision = playbook["revision"].clone();
    let again = walk.save(branching(), json!({})).unwrap();
    assert_eq!(again["playbook"]["revision"], revision);
    assert_eq!(again["playbook"]["maxStepEntries"], 5);
    let cleared = walk
        .save(branching(), json!({"maxStepEntries": null}))
        .unwrap();
    assert!(cleared["playbook"].get("maxStepEntries").is_none());

    let mut stale = walk.draft(branching(), json!({"maxStepEntries": 4}));
    stale["expectedPlaybookRevision"] = json!(1);
    let before = walk.state();
    assert!(
        walk.runtime
            .update_playbook(stale, routine_ids(), NOW)
            .is_err()
    );
    let mut stale = walk.draft(branching(), json!({"maxStepEntries": 4}));
    stale["expectedRevision"] = json!(1);
    assert!(matches!(
        walk.runtime.update_playbook(stale, routine_ids(), NOW),
        Err(CoreError::RevisionConflict)
    ));
    assert_eq!(walk.state(), before);
}

#[test]
fn a_repeated_report_takes_no_second_exit() {
    let mut walk = Walk::new(branching());
    walk.answer(Passed);
    walk.now += DAY_MS;
    let claim = walk
        .runtime
        .claim_next_playbook_step_or_idle(&walk.project, "once".into(), walk.now)
        .unwrap();
    let capability = claim.capability.unwrap();
    let verdict = || {
        vec![StewardStepVerdict {
            task_id: "pr-task".into(),
            verdict: Blocked,
            evidence: "What was seen.".into(),
            due_in_seconds: None,
            waiting_on: None,
        }]
    };
    walk.runtime
        .report_steward_step_verdicts(&capability, verdict(), "r1".into(), walk.now + 1)
        .unwrap();
    let before = walk.state();
    assert!(
        walk.runtime
            .report_steward_step_verdicts(&capability, verdict(), "r2".into(), walk.now + 2)
            .is_err()
    );
    assert_eq!(walk.state(), before);
}

/// A document written before steps had exits loads, walks in order, stays on
/// a no, and is stored without any trace of them.
#[test]
fn a_stored_playbook_without_exits_loads_and_walks_as_before() {
    let mut walk = Walk::new(json!([
        step("review", json!({})),
        step("verify", json!({}))
    ]));
    let traces = [
        "onYes",
        "onNo",
        "maxStepEntries",
        "exitTaken",
        "playbookTaskRoutes",
    ];
    let stored = walk.state();
    for trace in traces {
        assert!(!stored.contains(trace), "{trace}");
    }
    walk.runtime = CoreRuntime::new(
        Store::open(walk.root.join("state.json")).unwrap(),
        issue_core_write_authority_for_composition(),
        TerminalService::default(),
        2,
    )
    .unwrap();
    let blocked = walk.answer(Blocked);
    assert!(blocked.get("exitTaken").is_none());
    assert_eq!(walk.position(), PlaybookPosition::At(0));
    assert!(walk.answer(Passed).get("exitTaken").is_none());
    assert_eq!(walk.position(), PlaybookPosition::At(1));
    walk.push(HEAD_B);
    assert_eq!(walk.position(), PlaybookPosition::At(0));
    walk.answer(Passed);
    walk.answer(Passed);
    assert_eq!(walk.position(), PlaybookPosition::Done);
    let view = walk.view();
    assert!(view.get("taskRoutes").is_none() && view.get("stoppedTasks").is_none());
    for trace in traces {
        assert!(!walk.state().contains(trace), "{trace}");
    }
    // Exits added now take over where the Task stands.
    walk.move_by_hand(1);
    walk.save(
        json!([
            step("review", json!({})),
            step("verify", json!({"onNo": go_to("review")})),
        ]),
        json!({}),
    )
    .unwrap();
    assert_eq!(walk.position(), PlaybookPosition::At(1));
    walk.answer(Blocked);
    assert_eq!(walk.position(), PlaybookPosition::At(0));
}

#[test]
fn an_evaluator_reads_what_a_no_means_only_at_a_step_that_takes_one() {
    let mut walk = Walk::new(branching());
    walk.now += DAY_MS;
    let claim = walk
        .runtime
        .claim_next_playbook_step_or_idle(&walk.project, "first".into(), walk.now)
        .unwrap();
    assert!(claim.result["step"].get("onNo").is_none());
    walk.move_by_hand(1);
    walk.now += DAY_MS;
    let claim = walk
        .runtime
        .claim_next_playbook_step_or_idle(&walk.project, "second".into(), walk.now)
        .unwrap();
    assert_eq!(claim.result["step"]["onNo"]["reportStatus"], "blocked");
}

#[test]
fn the_change_path_is_kept_cleared_versioned_and_restored() {
    let mut walk = Walk::new(branching());
    assert!(!walk.state().contains("changePath"));
    let saved = walk
        .save(branching(), json!({"changePath": "pullRequestPerChange"}))
        .unwrap();
    assert_eq!(saved["playbook"]["changePath"], "pullRequestPerChange");
    // A client that does not know it keeps it, and saves nothing new.
    let again = walk.save(branching(), json!({})).unwrap();
    assert_eq!(again["playbook"], saved["playbook"]);
    assert!(
        walk.save(branching(), json!({"changePath": "sometimes"}))
            .is_err()
    );
    let cleared = walk.save(branching(), json!({"changePath": null})).unwrap();
    assert!(cleared["playbook"].get("changePath").is_none());
    assert!(cleared["playbook"]["revision"].as_u64() > saved["playbook"]["revision"].as_u64());
}
