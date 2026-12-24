//! What a Desktop Project's Playbook did before pull request sources, lines,
//! exits, actions, fixers, and run environments existed.
//!
//! `old_state.json` is a state file written by the code from before all of
//! that, and `old_behaviour.jsonl` is what the same code answered while the
//! walks below ran over that file. Everything read is compared, so a failure
//! here is a change a Desktop user can meet. One that is wanted is written
//! into the recorded line the failure names.

use super::*;
use crate::companion_integrations::playbook_runtime::StewardStepVerdict;
use crate::companion_integrations::tracker_runtime::AgentStepReportStatus;
use serde_json::json;
use std::path::{Path, PathBuf};
use termloop_domain::{
    DaemonProduct, PlaybookStepVerdict, PlaybookWaitingOn, PlaybookWaitingOnKind,
};
use termloop_store::{Store, issue_core_write_authority_for_composition};

const NOW: u64 = 1_000_000;
const HOUR: u64 = 60 * 60 * 1_000;
const TOKEN: &str = "implementer-token";

fn open(product: DaemonProduct, root: &Path, runtime_epoch: u64) -> CoreRuntime {
    let mut runtime = CoreRuntime::new_for(
        product,
        Store::open(root.join("state.json")).unwrap(),
        issue_core_write_authority_for_composition(),
        termloop_terminal::TerminalService::default(),
        runtime_epoch,
    )
    .unwrap();
    runtime.configure_agent_observations(crate::test_agent_observation_transport(root.into()));
    runtime.mcp_authorizer.register(
        "implementer".into(),
        runtime_epoch,
        AgentMcpRole::Interactive,
        TOKEN.into(),
    );
    runtime
}

struct Walk {
    product: DaemonProduct,
    runtime: CoreRuntime,
    root: PathBuf,
    project_id: String,
    log: Vec<Value>,
    checks: usize,
}

impl Walk {
    fn start(product: DaemonProduct, root: PathBuf) -> Self {
        let runtime = open(product, &root, 1);
        let project_id = runtime.store.tasks()[0].project_id.clone();
        Self {
            product,
            runtime,
            root,
            project_id,
            log: vec![],
            checks: 0,
        }
    }

    /// What was seen, and the state file this leaves behind.
    fn end(self) -> (Vec<Value>, Value) {
        let state = std::fs::read(self.root.join("state.json")).unwrap();
        (self.log, serde_json::from_slice(&state).unwrap())
    }

    fn note(&mut self, what: &str, value: Value) {
        self.log.push(json!({ "what": what, "value": value }));
    }

    fn outcome<T>(&mut self, what: &str, result: Result<T, CoreError>, show: fn(T) -> Value) {
        let value = match result {
            Ok(value) => show(value),
            Err(error) => json!({ "refused": error.to_string() }),
        };
        self.note(what, value);
    }

    fn look(&mut self, what: &str) {
        let project = json!({ "projectId": self.project_id });
        for (method, params) in [
            ("playbook.runtime", project.clone()),
            ("playbook.evaluationHistory", project),
            (
                "playbook.taskTimeline",
                json!({ "projectId": self.project_id, "taskId": "task-1" }),
            ),
        ] {
            let result = self.runtime.handle(method, params);
            self.outcome(&format!("{what}: {method}"), result, |value| value);
        }
        let findings = self.runtime.read_routine_findings(&self.project_id);
        self.outcome(&format!("{what}: findings"), findings, |value| value);
        let next = self.runtime.next_tracker_schedule_epoch_ms_at(NOW);
        self.note(&format!("{what}: next schedule"), json!(next));
    }

    fn claim(&mut self, at: u64) -> Option<StewardRoutineClaim> {
        self.checks += 1;
        let claim = self
            .runtime
            .claim_next_playbook_step_or_idle(
                &self.project_id,
                format!("check-{}", self.checks),
                at,
            )
            .unwrap();
        self.note("claim", claim.result.clone());
        claim.capability.is_some().then_some(claim)
    }

    fn verdict(
        &mut self,
        claim: &StewardRoutineClaim,
        verdict: PlaybookStepVerdict,
        evidence: &str,
        waits: Option<(PlaybookWaitingOnKind, &str)>,
        due_in_seconds: Option<u64>,
        at: u64,
    ) {
        let task_id = claim.result["step"]["tasks"][0]["taskId"]
            .as_str()
            .unwrap()
            .to_owned();
        let result = self.runtime.report_steward_step_verdicts(
            claim.capability.as_ref().unwrap(),
            vec![StewardStepVerdict {
                task_id,
                verdict,
                evidence: evidence.into(),
                due_in_seconds,
                waiting_on: waits.map(|(kind, reference)| PlaybookWaitingOn {
                    kind,
                    reference: Some(reference.into()),
                    watch_id: None,
                }),
            }],
            format!("report-{}", self.checks),
            at,
        );
        self.outcome("verdict", result, |value| value);
    }

    /// Claims whatever is due and answers every Task the same.
    fn answer_all(&mut self, verdict: PlaybookStepVerdict, evidence: &str, at: u64) {
        while let Some(claim) = self.claim(at) {
            self.verdict(&claim, verdict, evidence, None, None, at + 1_000);
            assert!(self.checks < 100, "the same question is asked forever");
        }
    }

    fn move_task(&mut self, task_id: &str, passed: u64, at: u64) {
        let revision = self.runtime.state_revision();
        let playbook = self
            .runtime
            .store
            .playbook_for_project(&self.project_id)
            .unwrap()
            .revision;
        let result = self.runtime.set_task_playbook_position(
            &self.project_id,
            task_id,
            passed,
            playbook,
            revision,
            at,
        );
        self.outcome("move by hand", result, |value| value);
    }

    /// "Run now" on the step task-1 stands at.
    fn run_now(&mut self, at: u64) {
        let (routine_id, _) = self
            .runtime
            .playbook_automatic_step_for_task("task-1")
            .unwrap();
        let ran = self.runtime.run_task_routine_now(&routine_id, "task-1", at);
        self.outcome("run now", ran, |value| json!(value));
    }

    /// Saves the Playbook as a client does: what it read, with one change.
    fn edit_playbook(&mut self, at: u64) {
        let project = json!({ "projectId": self.project_id });
        let mut read = self.runtime.handle("playbook.get", project).unwrap();
        let playbook = &mut read["playbook"];
        let mut steps = playbook["milestones"].take();
        let mut saved = playbook["savedPipelines"].take();
        let of_saved = saved
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .flat_map(|pipeline| pipeline["milestones"].as_array_mut().unwrap());
        for step in steps.as_array_mut().unwrap().iter_mut().chain(of_saved) {
            step.as_object_mut().unwrap().remove("routineId");
        }
        steps[0]["retryDelaySeconds"] = json!(900);
        let draft = json!({
            "projectId": self.project_id,
            "activePipelineName": playbook["activePipelineName"],
            "milestones": steps,
            "savedPipelines": saved,
            "expectedPlaybookRevision": playbook["revision"],
            "expectedRevision": read["stateRevision"],
        });
        let routine_ids = (0..8).map(|n| format!("later-routine-{n}")).collect();
        let edited = self.runtime.update_playbook(draft, routine_ids, at);
        self.outcome("edit the Playbook", edited, |value| value);
    }

    fn edit_routine(&mut self, at: u64) {
        let routines = self.runtime.store.tracker_configurations();
        let routine = routines
            .iter()
            .find(|routine| routine.id == "scan")
            .unwrap()
            .clone();
        let edited = self.runtime.update_tracker_configuration(
            &routine.id,
            routine.trigger_mode,
            routine.name,
            "Look for merged pull requests.".into(),
            routine.steward_instructions,
            routine.enabled,
            routine.schedule_interval_seconds,
            routine.action_handling,
            self.runtime.state_revision(),
            at,
        );
        self.outcome("edit the Routine", edited, |value| value);
    }

    fn step_report(&mut self, milestone: &str, at: u64) {
        let revision = self
            .runtime
            .store
            .playbook_for_project(&self.project_id)
            .unwrap()
            .revision;
        let result = self.runtime.report_task_agent_playbook_step(
            TOKEN,
            milestone,
            revision,
            AgentStepReportStatus::Reached,
            "Opened pull request #42 for review",
            at,
        );
        self.outcome("step report", result, |receipt| {
            json!({
                "result": receipt.result,
                "wakes": receipt.wake_step_scheduler,
                "moved": receipt.position_changed,
            })
        });
    }

    fn task(&mut self, method: &str, task_id: &str) {
        let revision = self.runtime.state_revision();
        let result = self.runtime.handle(
            method,
            json!({ "taskId": task_id, "expectedRevision": revision }),
        );
        // The Task's own record is another owner's; whether it was allowed is
        // what the Playbook sees.
        self.outcome(method, result, |_| json!("done"));
    }

    fn archive(&mut self, task_id: &str) {
        let ticket = self
            .runtime
            .handle("task.inspectArchive", json!({ "taskId": task_id }))
            .unwrap()["archive_ticket"]
            .clone();
        let result = self.runtime.handle(
            "task.archive",
            json!({ "taskId": task_id, "operationId": "archive", "archiveTicket": ticket }),
        );
        self.outcome("task.archive", result, |_| json!("done"));
    }

    fn deliver_on_enter(&mut self, at: u64) {
        for delivery in self.runtime.due_playbook_on_enter_deliveries(at) {
            self.note("on enter", json!(format!("{delivery:?}")));
            let sent = self.runtime.record_playbook_on_enter_sent(&delivery, at);
            self.outcome("on enter sent", sent, |value| json!(value));
        }
    }

    /// A running Session like the Agent's stored one, which opening the state
    /// left as not running.
    fn run_session(&mut self, id: &str, change: fn(&mut termloop_domain::SessionRecord)) {
        let sessions = self.runtime.store.sessions();
        let mut session = sessions
            .iter()
            .find(|session| session.id == "implementer")
            .unwrap()
            .clone();
        session.id = id.into();
        session.runtime_epoch = 1;
        session.lifecycle_state = "running".into();
        change(&mut session);
        self.runtime
            .store
            .insert_session(&self.runtime.write_authority, session)
            .unwrap();
    }

    /// Plans the evaluator of the next check as the server does and gives it
    /// the Session a launch would have made. Checks of Tasks without an
    /// Agent start none and are passed over.
    fn evaluator(&mut self) -> String {
        let (kind, plan, result) = loop {
            let claim = self.claim(termloop_platform::current_epoch_ms()).unwrap();
            match self.runtime.plan_playbook_evaluation(&claim).unwrap() {
                PlaybookEvaluationLaunch::Fork { plan, result, .. } => {
                    break ("fork", plan, result);
                }
                PlaybookEvaluationLaunch::Fresh { plan, result, .. } => {
                    break ("fresh", plan, result);
                }
                PlaybookEvaluationLaunch::Skipped(result) => self.note("no evaluator", result),
                _ => panic!("an evaluator of its own was expected"),
            }
        };
        self.note(
            "evaluator",
            json!({
                "kind": kind,
                "result": result,
                "agent": plan.agent_id,
                "name": plan.fork_name,
                "selection": plan.interactive_options,
            }),
        );
        let session_id = plan.session_id.clone();
        self.run_session(&session_id, |session| {
            session.process.template_ref =
                Some(crate::runtime::playbook_evaluation::EVALUATOR_TEMPLATE.into());
            session.resume_ref = None;
        });
        self.runtime.mcp_authorizer.register(
            session_id.clone(),
            plan.runtime_epoch,
            plan.mcp_role.clone(),
            "evaluator-token".into(),
        );
        self.runtime.pending_agent_forks.remove(&session_id);
        let read = self.runtime.read_playbook_evaluation("evaluator-token");
        self.outcome("the evaluator reads its step", read, |value| value);
        session_id
    }

    fn evaluator_exits(&mut self, session_id: &str) {
        self.runtime
            .store
            .mark_session_exited(&self.runtime.write_authority, session_id)
            .unwrap();
        let ended = self.runtime.obsolete_playbook_evaluator_sessions();
        self.outcome("the evaluator exited", ended, |ended| json!(ended));
    }

    fn restart(self, runtime_epoch: u64) -> Self {
        let Self {
            product,
            runtime,
            root,
            project_id,
            log,
            checks,
        } = self;
        drop(runtime);
        Self {
            product,
            runtime: open(product, &root, runtime_epoch),
            root,
            project_id,
            log,
            checks,
        }
    }
}

fn walk(product: DaemonProduct, root: PathBuf) -> (Vec<Value>, Value) {
    let mut walk = Walk::start(product, root);
    let playbook = walk
        .runtime
        .handle("playbook.get", json!({ "projectId": walk.project_id }));
    walk.outcome("playbook.get", playbook, |value| value);
    walk.look("opened");
    let read = walk.runtime.read_task_agent_playbook_step(TOKEN);
    walk.outcome("the Task Agent reads its step", read, |value| value);

    // Waits, changed waits, due times, and repeated answers.
    let mut at = NOW + 2 * HOUR;
    let wait = |number| Some((PlaybookWaitingOnKind::PullRequest, number));
    for (evidence, waits, due) in [
        ("Pull request 42 is a draft.", wait("42"), None),
        ("Pull request 42 is still a draft.", wait("42"), None),
        ("Pull request 43 replaced it.", wait("43"), Some(1_800)),
        ("Nothing to wait for by name.", None, None),
    ] {
        while let Some(claim) = walk.claim(at) {
            let verdict = PlaybookStepVerdict::Waiting;
            walk.verdict(&claim, verdict, evidence, waits, due, at + 1_000);
        }
        walk.look("waiting");
        at += 5 * HOUR;
    }
    walk.answer_all(PlaybookStepVerdict::Blocked, "CI is down.", at);
    let request = walk.runtime.record_playbook_steward_request(
        &walk.project_id.clone(),
        "task-1",
        termloop_domain::PlaybookStewardRequestKind::Message,
        "implementer",
        "Please look at CI",
        at + 2_000,
    );
    walk.outcome("steward request", request, |value| json!(value));
    walk.look("blocked");

    // Run now, an unused claim, and a report by the Task Agent.
    at += 10_000;
    walk.run_now(at);
    let claim = walk.claim(at).unwrap();
    let released = walk
        .runtime
        .release_steward_routine_claim(claim.capability.as_ref().unwrap());
    walk.note("released", json!(released));
    walk.step_report("branch", at + 1_000);
    walk.step_report("branch", at + 2_000);
    walk.step_report("review", at + 2_000);
    walk.look("reported");
    walk.answer_all(
        PlaybookStepVerdict::Passed,
        "The branch is there.",
        at + 20_000,
    );
    walk.look("passed");

    // A trusted report moves the Task; a human gate is only moved by hand.
    at += HOUR;
    walk.move_task("task-1", 1, at);
    walk.step_report("review", at + 1_000);
    walk.look("trusted");
    walk.answer_all(PlaybookStepVerdict::Passed, "Reviewed.", at + 2_000);
    walk.move_task("task-3", 3, at + 2_000);
    walk.answer_all(PlaybookStepVerdict::Waiting, "Not deployed.", at + 2_500);
    walk.deliver_on_enter(at + 10_000);
    walk.deliver_on_enter(at + 90_000);
    walk.deliver_on_enter(at + 91_000);
    walk.move_task("task-1", 3, at + 3_000);
    walk.look("moved by hand");
    walk.move_task("task-1", 0, at + 4_000);
    walk.move_task("task-1", 1, at + 5_000);
    walk.look("moved forward by hand");

    // A send-back, and one more than the step allows.
    for round in 0..2 {
        at += 5 * HOUR;
        let review = walk.runtime.store.playbook_configurations()[0].milestones[1]
            .routine_id
            .clone();
        let claim = loop {
            let claim = walk.claim(at).unwrap();
            if claim.result["step"]["milestoneId"] == "review" {
                break claim;
            }
            let verdict = PlaybookStepVerdict::Passed;
            walk.verdict(&claim, verdict, "Pushed again.", None, None, at);
        };
        let rewound = walk.runtime.report_steward_step_rewind(
            claim.capability.as_ref().unwrap(),
            "task-1",
            format!("Round {round} asked for changes."),
            format!("rewind-{round}"),
            at + 1_000,
        );
        walk.outcome("send back", rewound, |value| value);
        let ran = walk.runtime.run_task_routine_now(&review, "task-1", at);
        walk.outcome("run for one Task", ran, |value| json!(value));
    }
    walk.look("sent back");

    // A restart in the middle of a check, then a Task that leaves and returns.
    at += 5 * HOUR;
    let held = walk.claim(at);
    walk.note("held a claim", json!(held.is_some()));
    let mut walk = walk.restart(2);
    walk.look("restarted");
    if let Some(held) = held {
        let verdict = PlaybookStepVerdict::Passed;
        walk.verdict(&held, verdict, "Too late.", None, None, at + 1_000);
    }
    walk.answer_all(
        PlaybookStepVerdict::Waiting,
        "After the restart.",
        at + 5_000,
    );
    walk.task("task.close", "task-2");
    walk.answer_all(
        PlaybookStepVerdict::Waiting,
        "One Task closed.",
        at + 5 * HOUR,
    );
    walk.look("closed");
    walk.task("task.reopen", "task-2");
    walk.archive("task-3");
    walk.answer_all(
        PlaybookStepVerdict::Waiting,
        "One Task archived.",
        at + 10 * HOUR,
    );
    walk.look("reopened and archived");

    // Names saved before today's rule for names, sent back unchanged.
    walk.edit_playbook(at + 11 * HOUR);
    walk.edit_routine(at + 11 * HOUR);
    walk.end()
}

/// Evaluators: a fork of the Task's Agent that answers, one that exits, and
/// the fresh one that stands in for an Agent that cannot be forked.
fn walk_evaluators(product: DaemonProduct, root: PathBuf) -> (Vec<Value>, Value) {
    let mut walk = Walk::start(product, root);
    walk.run_session("agent", |_| {});
    let answered = walk.evaluator();
    let check_id = format!("check-{}", walk.checks);
    let completed = walk.runtime.complete_playbook_evaluation(
        "evaluator-token",
        &check_id,
        PlaybookStepVerdict::Waiting,
        "Pull request 44 has no approval.".into(),
        vec![],
        None,
        Some(json!({ "kind": "pullRequest", "reference": "44" })),
        None,
        None,
    );
    walk.outcome("the evaluator answers", completed, |value| value);
    walk.evaluator_exits(&answered);
    walk.look("evaluated");
    for forks in [true, false] {
        let mut transport = crate::test_agent_observation_transport(walk.root.clone());
        for agent in transport.agents.values_mut() {
            agent.native_fork_supported = forks;
        }
        walk.runtime.configure_agent_observations(transport);
        walk.run_now(termloop_platform::current_epoch_ms());
        let ended = walk.evaluator();
        walk.evaluator_exits(&ended);
        walk.look("the evaluator gave no answer");
        walk.claim(termloop_platform::current_epoch_ms() + 1_000);
    }
    walk.end()
}

/// Temporary paths, generated ids, and the real clock are named by the order
/// they first appear in, so two runs read the same. A long text is written
/// out once.
#[derive(Default)]
struct Plain {
    root: String,
    names: std::collections::HashMap<String, String>,
}

impl Plain {
    fn text(&mut self, text: &str) -> String {
        let text = text.replace(&self.root, "<root>");
        let is_id = |part: &str| {
            (part.len() == 36 && uuid::Uuid::parse_str(part).is_ok())
                || (part.len() == 32 && part.bytes().all(|byte| byte.is_ascii_hexdigit()))
        };
        text.split_inclusive(|character: char| {
            !character.is_ascii_alphanumeric() && character != '-'
        })
        .map(|part| {
            let word = part.trim_end_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
            if !is_id(word) {
                return part.to_owned();
            }
            let next = self.names.len() + 1;
            let name = self
                .names
                .entry(word.to_owned())
                .or_insert_with(|| format!("id{next}"));
            part.replace(word, name)
        })
        .collect()
    }

    fn value(&mut self, value: &Value) -> Value {
        match value {
            Value::String(text) => {
                let text = self.text(text);
                let next = self.names.len() + 1;
                match self.names.get(&text) {
                    Some(name) => json!(name),
                    None if text.len() > 80 => {
                        self.names.insert(text.clone(), format!("<text {next}>"));
                        json!(format!("<text {next}> {text}"))
                    }
                    None => json!(text),
                }
            }
            Value::Number(number) if number.as_u64().is_some_and(|n| n > 1_000_000_000_000) => {
                json!("<clock>")
            }
            Value::Array(items) => items.iter().map(|item| self.value(item)).collect(),
            Value::Object(fields) => fields
                .iter()
                .map(|(key, field)| (self.text(key), self.value(field)))
                .collect::<serde_json::Map<_, _>>()
                .into(),
            other => other.clone(),
        }
    }
}

fn fresh_root(state: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("termloop-desktop-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let written = json!(root).to_string();
    let state = state.replace("<root>", written.trim_matches('"'));
    std::fs::write(root.join("state.json"), state).unwrap();
    root
}

/// Everything both walks saw over `state`, one line each.
fn behaviour(product: DaemonProduct, state: &str) -> String {
    let mut lines = Vec::new();
    for (name, walk) in [
        (
            "steps",
            walk as fn(DaemonProduct, PathBuf) -> (Vec<Value>, Value),
        ),
        ("evaluators", walk_evaluators),
    ] {
        let root = fresh_root(state);
        let mut plain = Plain {
            root: root.to_string_lossy().into_owned(),
            ..Plain::default()
        };
        let (log, state) = walk(product, root.clone());
        for entry in log
            .into_iter()
            .chain([json!({ "what": "state", "value": state })])
        {
            let mut entry = plain.value(&entry);
            entry["walk"] = json!(name);
            lines.push(entry.to_string());
        }
        std::fs::remove_dir_all(root).unwrap();
    }
    lines.join("\n") + "\n"
}

/// What is said besides the old behaviour: who moved a Task by hand. Older
/// clients ignore fields they do not know.
const ADDED: [&str; 4] = [
    "decidedBy",
    "handDecision",
    "lastManualMoves",
    "playbook_manual_moves",
];

/// Every place where `new` is not `old`, as `path: old -> new`.
fn differences(path: &str, old: &Value, new: &Value, found: &mut Vec<String>) {
    match (old, new) {
        (Value::Object(old), Value::Object(new)) => {
            for key in old.keys().chain(
                new.keys()
                    .filter(|key| !old.contains_key(*key) && !ADDED.contains(&key.as_str())),
            ) {
                differences(
                    &format!("{path}.{key}"),
                    old.get(key).unwrap_or(&json!("<absent>")),
                    new.get(key).unwrap_or(&json!("<absent>")),
                    found,
                );
            }
        }
        (Value::Array(old), Value::Array(new)) if old.len() == new.len() => {
            for (index, (old, new)) in old.iter().zip(new).enumerate() {
                differences(&format!("{path}[{index}]"), old, new, found);
            }
        }
        _ if old == new => {}
        _ => found.push(format!("{path}: {old} -> {new}")),
    }
}

#[test]
fn the_old_state_file_behaves_as_it_did_on_a_desktop_daemon() {
    behaves_as_recorded(DaemonProduct::Desktop);
}

/// Nothing in that file is of Teams, so a Teams daemon walks it alike.
#[test]
fn the_old_state_file_behaves_as_it_did_on_a_teams_daemon() {
    behaves_as_recorded(DaemonProduct::Teams);
}

fn behaves_as_recorded(product: DaemonProduct) {
    let old = include_str!("desktop_state_tests/old_behaviour.jsonl");
    let new = behaviour(product, include_str!("desktop_state_tests/old_state.json"));
    let mut found = Vec::new();
    for (index, (old, new)) in old.lines().zip(new.lines()).enumerate() {
        let (old, new) = [old, new]
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .into();
        let place = format!("line {} ({})", index + 1, old["what"].as_str().unwrap());
        differences(&place, &old, &new, &mut found);
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    assert_eq!(old.lines().count(), new.lines().count());
}
