//! The first run of a step's agent is its trial. It is an ordinary run that
//! starts, acts, and counts like every other; this only watches it.
//!
//! What a trial is at follows from the records of the step's own runs, looked
//! at on every pass of the server, so a restart loses nothing and repeats
//! nothing. After the run a helper (`helper.rs`) finds out how the step is
//! best done and keeps that on the step. Where the run ended for a technical
//! reason the server asks the step again for the same change, at most twice.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use termloop_domain::{
    AgentWorkOrigin, PlaybookActionReason, PlaybookActionRun, PlaybookActionState,
    PlaybookEvaluationOutcome as Outcome, PlaybookEvaluationRecord, PlaybookGateKind,
    PlaybookMilestone, PlaybookStepAction, PlaybookStepActionKind, PlaybookStepAnswer,
    PlaybookStepTrial, PlaybookStepTrialAction, PlaybookStepTrialState as State, PlaybookStepWay,
    STEP_TECHNICAL_ENDS_MAX, STEP_TRIAL_TEXT_MAX_BYTES, one_line, step_trial_action,
};
use termloop_invocation::ToldStepWay;

use crate::{CoreError, CoreRuntime, store_error};

pub(crate) mod helper;
mod left_out;

#[cfg(test)]
pub(crate) mod tests;

/// How long a step is not asked by itself while a helper looks for what
/// stopped it. Renewed on every pass.
const HOLD_MS: u64 = 10 * 60 * 1_000;

/// How a run that is over ended.
enum End {
    Good,
    /// Something of the server or its environment stopped it. The sentence is
    /// the run's own.
    Technical(String),
    /// Only a person can go on: it may have acted, or lacks something no
    /// helper can give it.
    Final(String),
    /// It was called off, so it says nothing about the step.
    Unused,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetTrial {
    project_id: String,
    milestone_id: String,
    answer: Option<PlaybookStepAnswer>,
    kind: Option<PlaybookStepActionKind>,
    on: bool,
    expected_revision: Option<u64>,
}

/// One sentence people are shown.
fn sentence(text: &str, otherwise: &str) -> String {
    let text = one_line(text, STEP_TRIAL_TEXT_MAX_BYTES);
    if text.is_empty() || termloop_domain::may_not_be_public(&text) {
        otherwise.to_owned()
    } else {
        text
    }
}

fn fingerprint(asked: &Value) -> String {
    Sha256::digest(asked.to_string().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn action_of(
    step: &PlaybookMilestone,
    wanted: PlaybookStepTrialAction,
) -> Option<&PlaybookStepAction> {
    match wanted.answer {
        PlaybookStepAnswer::Yes => &step.on_yes_actions,
        PlaybookStepAnswer::No => &step.on_no_actions,
    }
    .iter()
    .find(|action| action.kind() == wanted.kind)
}

/// Of what an action asks and who does it. Its name is for people.
fn action_fingerprint(action: &PlaybookStepAction) -> String {
    let mut asked = json!(action);
    if let Some(fields) = asked.as_object_mut() {
        for field in ["name", "jobId", "waits"] {
            fields.remove(field);
        }
    }
    fingerprint(&asked)
}

/// Of the question of the agent that answers a step, and which agent it is.
fn answer_fingerprint(prompt: &str, step: &PlaybookMilestone) -> String {
    fingerprint(&json!([prompt, step.team_agent_id, step.evaluator_models]))
}

/// How one of a step's agents does it, as a person or their assistant wrote
/// it.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StepWayDraft {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answer: Option<PlaybookStepAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<PlaybookStepActionKind>,
    /// `null` removes it.
    pub(crate) way: Option<PlaybookStepWay>,
}

fn action_named(
    answer: Option<PlaybookStepAnswer>,
    kind: Option<PlaybookStepActionKind>,
) -> Result<Option<PlaybookStepTrialAction>, CoreError> {
    match (answer, kind) {
        (None, None) => Ok(None),
        (Some(answer), Some(kind)) => Ok(Some(PlaybookStepTrialAction { answer, kind })),
        _ => Err(CoreError::InvalidParams(
            "an action is named by its answer and its kind".into(),
        )),
    }
}

/// Puts `ways` in the place of what the step's agents learnt. `prompt` is what
/// the step asks from now on.
pub(crate) fn replace_ways(
    step: &mut PlaybookMilestone,
    prompt: &str,
    ways: &[StepWayDraft],
    now: u64,
) -> Result<(), CoreError> {
    let refused = |problem: &str| {
        CoreError::InvalidParams(format!("ways of step \"{}\": {problem}", step.title))
    };
    let mut trials = step.trials.clone();
    for draft in ways {
        let action = action_named(draft.answer, draft.kind)?;
        let asked_for = match action {
            None if step.deterministic_check.is_none() => Some(answer_fingerprint(prompt, step)),
            None => None,
            Some(wanted) => action_of(step, wanted)
                .filter(|action| action.pull_request().is_some())
                .map(action_fingerprint),
        }
        .ok_or_else(|| refused("only an agent that answers or opens a pull request has one"))?;
        let way = draft.way.clone().filter(|way| !way.is_empty());
        if let Some(way) = &way {
            if let Some(problem) = way.problem() {
                return Err(refused(&problem));
            }
            if way
                .texts()
                .any(|text| termloop_domain::may_not_be_public(text))
            {
                return Err(refused("leave passwords, tokens, and e-mail addresses out"));
            }
        }
        // Only a trial finds out what may be left out: here it stays or goes.
        let known = trials
            .iter()
            .find(|trial| trial.action == action)
            .and_then(|trial| trial.way.as_ref());
        let is_known = |left_out| known.is_some_and(|known| known.left_out.contains(left_out));
        let way = way.map(|way| PlaybookStepWay {
            seen_at_commit: known.and_then(|known| known.seen_at_commit.clone()),
            seen_at_epoch_ms: known.and_then(|known| known.seen_at_epoch_ms),
            seen_in: known.and_then(|known| known.seen_in.clone()),
            ..way
        });
        if way
            .iter()
            .flat_map(|way| &way.left_out)
            .any(|left_out| !is_known(left_out))
        {
            return Err(refused(
                "leftOut may only lose entries. A trial adds them once it saw them fail without a change",
            ));
        }
        let silent = way
            .as_ref()
            .zip(known)
            .and_then(|(way, known)| way.leaves_out_in_silence(known));
        if let Some(problem) = silent {
            return Err(refused(&problem));
        }
        match trials.iter_mut().find(|trial| trial.action == action) {
            Some(known) if known.asked_for == asked_for => known.way = way,
            Some(known) => {
                *known = PlaybookStepTrial {
                    way,
                    ..PlaybookStepTrial::open(action, asked_for, now)
                }
            }
            None => trials.push(PlaybookStepTrial {
                way,
                ..PlaybookStepTrial::open(action, asked_for, now)
            }),
        }
    }
    step.trials = trials;
    Ok(())
}

fn has_begun(run: &PlaybookActionRun) -> bool {
    run.work.is_some() || run.last_attempt_at_epoch_ms.is_some()
}

fn seconds(started: u64, finished: Option<u64>) -> Option<u64> {
    finished.map(|at| at.saturating_sub(started) / 1_000)
}

impl CoreRuntime {
    /// Looks at every step's trial once. Returns whether anything a client
    /// shows changed.
    pub fn advance_step_trials(&mut self, now: u64) -> bool {
        let projects = self
            .store
            .playbook_configurations()
            .iter()
            .map(|playbook| playbook.project_id.clone())
            .collect::<Vec<_>>();
        let mut changed = false;
        for project_id in projects {
            let steps = self.advanced_trials(&project_id, now);
            if !steps.is_empty() {
                changed |= self
                    .store
                    .keep_step_trials(&self.write_authority, &project_id, steps)
                    .is_ok();
            }
            self.hold_steps_with_a_helper(&project_id, now);
        }
        changed
    }

    /// The steps whose trials changed, with all of their trials.
    fn advanced_trials(&self, project_id: &str, now: u64) -> Vec<(String, Vec<PlaybookStepTrial>)> {
        let Some(playbook) = self.store.playbook_for_project(project_id) else {
            return Vec::new();
        };
        playbook
            .milestones
            .iter()
            .filter_map(|step| {
                let trials = self
                    .trials_wanted(step)
                    .into_iter()
                    .map(|(action, asked_for)| {
                        let known = step.trials.iter().find(|trial| trial.action == action);
                        let trial = match known {
                            Some(known) if known.asked_for == asked_for => known.clone(),
                            // Turned off for the step, whatever it asks.
                            Some(known) if known.state == State::Off => PlaybookStepTrial {
                                asked_for,
                                ..known.clone()
                            },
                            _ => PlaybookStepTrial::open(action, asked_for, now),
                        };
                        self.advanced(project_id, step, trial, now)
                    })
                    .collect::<Vec<_>>();
                (trials != step.trials).then(|| (step.id.clone(), trials))
            })
            .collect()
    }

    /// The agents of a step that have a trial, each with what it is asked.
    fn trials_wanted(
        &self,
        step: &PlaybookMilestone,
    ) -> Vec<(Option<PlaybookStepTrialAction>, String)> {
        let answers = (step.gate == PlaybookGateKind::Automatic
            && step.deterministic_check.is_none())
        .then(|| {
            let mut routines = self.store.tracker_configurations().iter();
            routines.find(|routine| routine.id == step.routine_id)
        })
        .flatten()
        .map(|routine| (None, answer_fingerprint(&routine.prompt, step)));
        let actions = [
            (PlaybookStepAnswer::Yes, &step.on_yes_actions),
            (PlaybookStepAnswer::No, &step.on_no_actions),
        ]
        .into_iter()
        .flat_map(|(answer, actions)| actions.iter().map(move |action| (answer, action)))
        .filter_map(|(answer, action)| {
            let key = step_trial_action(answer, action)?;
            Some((Some(key), action_fingerprint(action)))
        });
        answers.into_iter().chain(actions).collect()
    }

    fn advanced(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        trial: PlaybookStepTrial,
        now: u64,
    ) -> PlaybookStepTrial {
        match trial.state {
            State::Off | State::Helping => trial,
            State::Open => self.with_its_first_run(project_id, step, trial),
            State::Running => self.with_its_runs_end(project_id, step, trial, now),
            State::Done | State::Failed => self.after_later_runs(project_id, step, trial, now),
        }
    }

    /// The step's own checks, those an admin tried by hand left out.
    fn checks_of<'a>(
        &'a self,
        project_id: &'a str,
        step: &'a PlaybookMilestone,
    ) -> impl Iterator<Item = &'a PlaybookEvaluationRecord> {
        self.store.playbook_evaluations().iter().filter(move |run| {
            !run.trial && run.project_id == project_id && run.milestone_id == step.id
        })
    }

    fn with_its_first_run(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        trial: PlaybookStepTrial,
    ) -> PlaybookStepTrial {
        let first = match trial.action {
            None => self
                .checks_of(project_id, step)
                .filter(|run| run.started_at_epoch_ms >= trial.since_epoch_ms)
                .filter(|run| run.outcome != Outcome::Interrupted)
                .min_by_key(|run| run.started_at_epoch_ms)
                .map(|run| (&run.id, &run.task_id)),
            Some(action) => self
                .store
                .playbook_action_runs()
                .iter()
                .filter(|run| {
                    !run.trial
                        && run.project_id == project_id
                        && run.milestone_id == step.id
                        && run.answer == action.answer
                        && run.kind == action.kind
                        && has_begun(run)
                        && run
                            .last_attempt_at_epoch_ms
                            .unwrap_or_default()
                            .max(run.created_at_epoch_ms)
                            >= trial.since_epoch_ms
                })
                .min_by_key(|run| run.created_at_epoch_ms)
                .map(|run| (&run.id, &run.task_id)),
        };
        let Some((run_id, task_id)) = first else {
            return trial;
        };
        PlaybookStepTrial {
            state: State::Running,
            runs: vec![run_id.clone()],
            task_id: Some(task_id.clone()),
            ..trial
        }
    }

    fn with_its_runs_end(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        trial: PlaybookStepTrial,
        now: u64,
    ) -> PlaybookStepTrial {
        // Its change is gone, or the run said nothing: the next one counts.
        let again = |mut trial: PlaybookStepTrial| {
            trial.runs.pop();
            if trial.runs.is_empty() || trial.action.is_some() {
                trial.runs.clear();
                trial.state = State::Open;
                trial.task_id = None;
            } else {
                trial.repeats = true;
            }
            trial.since_epoch_ms = now;
            trial
        };
        if trial.repeats {
            return self.with_its_repeat(project_id, step, trial, now);
        }
        let Some(run_id) = trial.runs.last() else {
            return again(trial);
        };
        let (end, seconds, ran) = match trial.action {
            None => {
                let Some(run) = self
                    .checks_of(project_id, step)
                    .find(|run| run.id == *run_id)
                else {
                    return again(trial);
                };
                let Some(end) = self.check_end(run) else {
                    return trial;
                };
                let ran = run.commands.is_some_and(|commands| commands.ran > 0);
                let seconds = seconds(run.started_at_epoch_ms, run.finished_at_epoch_ms);
                (end, seconds, ran)
            }
            Some(_) => {
                let Some(run) = self.action_run(run_id) else {
                    return again(trial);
                };
                let Some(end) = self.action_end(run) else {
                    return trial;
                };
                let work = run
                    .work
                    .as_ref()
                    .and_then(|work| self.agent_work_record(&work.id));
                let ran = work
                    .and_then(|work| work.commands)
                    .is_some_and(|commands| commands.ran > 0);
                let started = work
                    .and_then(|work| work.started_at_epoch_ms)
                    .or(run.last_attempt_at_epoch_ms)
                    .unwrap_or(run.created_at_epoch_ms);
                (end, seconds(started, run.finished_at_epoch_ms), ran)
            }
        };
        let mut trial = trial;
        let technical = matches!(end, End::Technical(_));
        let gets_help =
            (technical || ran) && self.step_can_be_helped(project_id, step, trial.action);
        match end {
            End::Unused => return again(trial),
            End::Good => {
                trial.usage.seconds = seconds;
                trial.missing = None;
                trial.state = State::Done;
            }
            End::Technical(said) => {
                trial.state = State::Failed;
                // What the helper said is missing is plainer than that.
                trial.missing = trial.missing.or(Some(said));
            }
            End::Final(said) => {
                trial.state = State::Failed;
                trial.missing = Some(said);
                trial.technical = false;
                trial.since_epoch_ms = now;
                return trial;
            }
        }
        trial.technical = technical;
        trial.since_epoch_ms = now;
        // Nothing would come of a helper that may not have it run again.
        if gets_help && (!technical || trial.may_repeat()) {
            trial.state = State::Helping;
            trial.begun = 0;
        }
        trial
    }

    /// The same change was to be asked again.
    fn with_its_repeat(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        mut trial: PlaybookStepTrial,
        now: u64,
    ) -> PlaybookStepTrial {
        let task_id = trial.task_id.clone().unwrap_or_default();
        let next = self
            .checks_of(project_id, step)
            .filter(|run| run.task_id == task_id && !trial.has_run(&run.id))
            .filter(|run| run.started_at_epoch_ms >= trial.since_epoch_ms)
            .filter(|run| run.outcome != Outcome::Interrupted)
            .min_by_key(|run| run.started_at_epoch_ms);
        if let Some(run) = next {
            trial.runs.push(run.id.clone());
            trial.repeats = false;
        } else if self
            .askable_step_assignment(&step.routine_id, &task_id)
            .is_none()
        {
            // The change left the step, so the next one shows whether it works.
            trial.repeats = false;
            trial.technical = false;
            trial.runs.clear();
            trial.task_id = None;
            trial.state = State::Open;
            trial.since_epoch_ms = now;
        }
        trial
    }

    /// A trial that is over is looked at again only when its step ends for
    /// technical reasons again and again, when one that failed works, or when
    /// what it leaves out has to be proved again.
    fn after_later_runs(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        trial: PlaybookStepTrial,
        now: u64,
    ) -> PlaybookStepTrial {
        let is_old =
            trial.state == State::Done && self.is_to_be_seen_again(project_id, step, &trial, now);
        let looked_at_again =
            |trial: PlaybookStepTrial, run_id: &str, task_id: &str| PlaybookStepTrial {
                state: State::Running,
                runs: vec![run_id.to_owned()],
                task_id: Some(task_id.to_owned()),
                technical: false,
                repeats: false,
                begun: 0,
                asked_for_setup: false,
                missing: None,
                proposal: None,
                ..trial
            };
        // An action is not helped twice for its failures; one that works lacks
        // nothing any more.
        if let Some(action) = trial.action {
            if trial.state != State::Failed && !is_old {
                return trial;
            }
            let works = self.store.playbook_action_runs().iter().rev().find(|run| {
                !run.trial
                    && run.project_id == project_id
                    && run.milestone_id == step.id
                    && run.answer == action.answer
                    && run.kind == action.kind
                    && run.state == PlaybookActionState::Done
                    && run.finished_at_epoch_ms > Some(trial.since_epoch_ms)
            });
            let Some(works) = works else {
                return trial;
            };
            if is_old {
                return looked_at_again(trial, &works.id, &works.task_id);
            }
            return PlaybookStepTrial {
                state: State::Done,
                technical: false,
                missing: None,
                ..trial
            };
        }
        let mut later = self
            .checks_of(project_id, step)
            .filter_map(|run| Some((run.finished_at_epoch_ms?, run)))
            .filter(|(at, run)| {
                *at > trial.since_epoch_ms && !matches!(run.outcome, Outcome::Interrupted)
            })
            .collect::<Vec<_>>();
        later.sort_by_key(|(at, _)| *at);
        let is_technical =
            |run: &PlaybookEvaluationRecord| matches!(self.check_end(run), Some(End::Technical(_)));
        let Some((_, last)) = later.last() else {
            return trial;
        };
        let in_a_row = later
            .iter()
            .rev()
            .take_while(|(_, run)| is_technical(run))
            .count();
        let is_wanted = match trial.state {
            State::Done => in_a_row >= STEP_TECHNICAL_ENDS_MAX || (is_old && in_a_row == 0),
            // It works now, so there is something to learn from.
            _ => in_a_row == 0,
        };
        if !is_wanted {
            return trial;
        }
        looked_at_again(trial, &last.id, &last.task_id)
    }

    /// `None` while it runs.
    fn check_end(&self, run: &PlaybookEvaluationRecord) -> Option<End> {
        const SAID: &str = "The agent stopped before it could answer.";
        let error = self
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| {
                answer.task_id == run.task_id
                    && answer.milestone_id == run.milestone_id
                    && answer.decided_at_epoch_ms >= run.started_at_epoch_ms
                    // Else it is of another check of the same step.
                    && answer.evidence == run.evidence
            })
            .and_then(|answer| answer.technical_error.as_ref());
        Some(match run.outcome {
            Outcome::InProgress => return None,
            Outcome::Interrupted => End::Unused,
            _ if error.is_some_and(|error| error.needs.is_some()) => {
                End::Final(sentence(&run.evidence, SAID))
            }
            Outcome::Failed => End::Technical(sentence(&run.evidence, SAID)),
            _ if error.is_some() => End::Technical(sentence(&run.evidence, SAID)),
            Outcome::Passed | Outcome::Waiting | Outcome::Blocked | Outcome::Rewound => End::Good,
        })
    }

    fn action_run(&self, run_id: &str) -> Option<&PlaybookActionRun> {
        let mut runs = self.store.playbook_action_runs().iter();
        runs.find(|run| run.id == run_id)
    }

    /// `None` while it runs.
    fn action_end(&self, run: &PlaybookActionRun) -> Option<End> {
        const SAID: &str = "The agent could not finish this. Its run says how far it came.";
        if !run.state.is_over() {
            return None;
        }
        if matches!(
            run.reason,
            Some(
                PlaybookActionReason::NoLongerNeeded
                    | PlaybookActionReason::ActionRemoved
                    | PlaybookActionReason::Cancelled
            )
        ) {
            return Some(End::Unused);
        }
        let said = sentence(run.message.as_deref().unwrap_or_default(), SAID);
        Some(match run.state {
            PlaybookActionState::Done => End::Good,
            PlaybookActionState::Failed if self.is_repeatable(run) => End::Technical(said),
            _ => End::Final(said),
        })
    }

    /// Whether this run certainly left nothing outside TermLoop, so that it
    /// may run again without a person: only one that opens a pull request can
    /// be, as the server itself pushes for it.
    fn is_repeatable(&self, run: &PlaybookActionRun) -> bool {
        run.kind == PlaybookStepActionKind::PullRequest
            && run.state == PlaybookActionState::Failed
            && run.pull_request.is_none()
            && matches!(
                run.reason,
                Some(
                    PlaybookActionReason::AgentCouldNotStart
                        | PlaybookActionReason::TimedOut
                        | PlaybookActionReason::ChangeNotSubmitted
                )
            )
            && run
                .work
                .as_ref()
                .and_then(|work| self.agent_work_record(&work.id))
                .is_some_and(|work| {
                    work.state.is_over()
                        && work.pushed_commit.is_none()
                        && work.pull_request_number.is_none()
                })
    }

    /// Whether a helper could prove anything: the agent works in a container
    /// of the Project, and a helper can run on this server.
    fn step_can_be_helped(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        action: Option<PlaybookStepTrialAction>,
    ) -> bool {
        self.step_environment(project_id, step, action).is_some()
            && self.step_helper_agent().is_some()
    }

    /// Asks the step again for the change of the trial, at once and by an
    /// agent. Whether it will run.
    fn run_step_again(
        &mut self,
        project_id: &str,
        step: &PlaybookMilestone,
        trial: &PlaybookStepTrial,
        now: u64,
    ) -> bool {
        if trial.action.is_some() {
            return trial.runs.last().is_some_and(|run_id| {
                self.store
                    .repeat_playbook_action_run(&self.write_authority, project_id, run_id, None)
                    .is_ok()
            });
        }
        let Some(task_id) = &trial.task_id else {
            return false;
        };
        self.forget_answered_steps(std::slice::from_ref(task_id));
        // `Ok(false)`: it is asked already.
        self.run_task_routine_now(&step.routine_id, task_id, now)
            .is_ok()
    }

    /// Whether the last run of the trial may be repeated for its change.
    fn trial_may_run_again(&self, step: &PlaybookMilestone, trial: &PlaybookStepTrial) -> bool {
        let Some(run_id) = trial.runs.last().filter(|_| trial.may_repeat()) else {
            return false;
        };
        if trial.action.is_some() {
            return self
                .action_run(run_id)
                .is_some_and(|run| self.is_repeatable(run) && run.run_again().is_some());
        }
        let acts_outside = self
            .team_agent(step.team_agent_id.as_deref())
            .is_some_and(|agent| {
                !agent.outside_tools.is_empty() || !agent.outside_services.is_empty()
            });
        !acts_outside
            && trial.task_id.as_deref().is_some_and(|task_id| {
                self.askable_step_assignment(&step.routine_id, task_id)
                    .is_some()
                    && self.change_is_on(task_id)
            })
    }

    /// Asked now, the step would only end the same way.
    fn hold_steps_with_a_helper(&mut self, project_id: &str, now: u64) {
        let held = self
            .store
            .playbook_for_project(project_id)
            .into_iter()
            .flat_map(|playbook| &playbook.milestones)
            .filter_map(|step| {
                let trial = step.trials.iter().find(|trial| trial.action.is_none())?;
                (trial.state == State::Helping && trial.technical)
                    .then(|| Some((step.routine_id.clone(), trial.task_id.clone()?)))?
            })
            .collect::<Vec<_>>();
        for step in held {
            self.tracker_runtime
                .hold_step_task(step, now.saturating_add(HOLD_MS));
        }
    }

    pub(crate) fn step_of(&self, project_id: &str, step_id: &str) -> Option<&PlaybookMilestone> {
        self.store
            .playbook_for_project(project_id)?
            .milestones
            .iter()
            .find(|step| step.id == step_id)
    }

    /// How the step is best done, for an agent about to do it.
    pub(crate) fn told_step_way(
        &self,
        project_id: &str,
        step_id: &str,
        action: Option<PlaybookStepTrialAction>,
    ) -> Option<ToldStepWay> {
        let step = self.step_of(project_id, step_id)?;
        let trial = step.trials.iter().find(|trial| trial.action == action)?;
        // What was learnt for another question may be wrong for this one.
        let asked_for = self
            .trials_wanted(step)
            .into_iter()
            .find(|(wanted, _)| *wanted == action)?
            .1;
        (trial.asked_for == asked_for).then_some(())?;
        let now = termloop_platform::current_epoch_ms();
        Some(ToldStepWay {
            way: self.way_that_holds(project_id, step, trial, now)?,
            usage: trial.usage,
        })
    }

    /// The same for work a step's action asked for.
    pub(crate) fn way_of_work(
        &self,
        project_id: &str,
        origin: &AgentWorkOrigin,
    ) -> Option<ToldStepWay> {
        let run = self.action_run(&origin.action_run_id)?;
        let action = PlaybookStepTrialAction {
            answer: run.answer,
            kind: run.kind,
        };
        self.told_step_way(project_id, &run.milestone_id, Some(action))
    }

    fn is_run_of_a_trial(&self, project_id: &str, step_id: &str, run_id: &str) -> bool {
        self.step_of(project_id, step_id)
            .is_some_and(|step| step.trials.iter().any(|trial| trial.has_run(run_id)))
    }

    /// Whether this check is the step's trial, or a repeat of it.
    pub(crate) fn is_first_run(&self, run: &PlaybookEvaluationRecord) -> bool {
        !run.trial && self.is_run_of_a_trial(&run.project_id, &run.milestone_id, &run.id)
    }

    pub(crate) fn is_first_action(&self, run: &PlaybookActionRun) -> bool {
        !run.trial && self.is_run_of_a_trial(&run.project_id, &run.milestone_id, &run.id)
    }

    /// Keeps how much memory a run of a trial used, once its container ended.
    pub(crate) fn note_trial_memory(&mut self, project_id: &str, run_id: &str, memory_mb: u32) {
        // The container of a pull request's agent goes by its work.
        let run_id = self
            .store
            .playbook_action_runs()
            .iter()
            .find(|run| run.work.as_ref().is_some_and(|work| work.id == run_id))
            .map_or(run_id, |run| run.id.as_str())
            .to_owned();
        let Some(step) = self
            .store
            .playbook_for_project(project_id)
            .into_iter()
            .flat_map(|playbook| &playbook.milestones)
            .find(|step| step.trials.iter().any(|trial| trial.has_run(&run_id)))
        else {
            return;
        };
        let mut trials = step.trials.clone();
        for trial in &mut trials {
            if trial.has_run(&run_id) {
                trial.usage.memory_mb = Some(memory_mb);
            }
        }
        let steps = vec![(step.id.clone(), trials)];
        let _ = self
            .store
            .keep_step_trials(&self.write_authority, project_id, steps);
    }

    /// `playbook.stepTrialSet`: the small x turns a trial off that did not
    /// begin, "Try again" forgets what was learnt and lets the next run be one.
    pub(crate) fn set_step_trial(&mut self, params: Value) -> Result<Value, CoreError> {
        let params: SetTrial = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("trial of a step".into()))?;
        let project_id = params.project_id;
        if params
            .expected_revision
            .is_some_and(|revision| revision != self.store.revision())
        {
            return Err(CoreError::RevisionConflict);
        }
        let action = action_named(params.answer, params.kind)?;
        let step = self
            .step_of(&project_id, &params.milestone_id)
            .ok_or(CoreError::NotFound)?;
        let (_, asked_for) = self
            .trials_wanted(step)
            .into_iter()
            .find(|(wanted, _)| *wanted == action)
            .ok_or_else(|| {
                CoreError::InvalidParams("no agent does this, so it has no trial".into())
            })?;
        let mut trials = step.trials.clone();
        let at = trials.iter().position(|trial| trial.action == action);
        if at.is_some_and(|at| matches!(trials[at].state, State::Running | State::Helping)) {
            return Err(CoreError::InvalidParams(
                "this step is being tried right now".into(),
            ));
        }
        let now = termloop_platform::current_epoch_ms();
        let mut trial = PlaybookStepTrial::open(action, asked_for, now);
        if !params.on {
            trial.state = State::Off;
            // What an earlier one taught stays true.
            trial.way = at.and_then(|at| trials[at].way.clone());
        }
        match at {
            Some(at) => trials[at] = trial,
            None => trials.push(trial),
        }
        let step_id = params.milestone_id;
        self.store
            .keep_step_trials(&self.write_authority, &project_id, vec![(step_id, trials)])
            .map_err(store_error)?;
        Ok(json!({ "stateRevision": self.store.revision() }))
    }

    /// What clients are shown of a step's trials.
    pub(crate) fn step_learning(step: &PlaybookMilestone) -> Vec<Value> {
        step.trials
            .iter()
            .map(|trial| {
                let mut row = json!({ "state": trial.state });
                if let Some(action) = trial.action {
                    row["answer"] = json!(action.answer);
                    row["kind"] = json!(action.kind);
                }
                for (field, text) in [("missing", &trial.missing), ("proposal", &trial.proposal)] {
                    if let Some(text) = text {
                        row[field] = json!(text);
                    }
                }
                if let Some(way) = &trial.way {
                    row["way"] = json!({
                        "commands": way.commands,
                        "needs": way.needs,
                        "leftOut": way.left_out,
                        "hints": way.hints,
                    });
                    if let Some(commit) = &way.seen_at_commit {
                        row["way"]["seenAtCommit"] = json!(commit);
                    }
                }
                if let Some(seconds) = trial.usage.seconds {
                    row["usualSeconds"] = json!(seconds);
                }
                if let Some(memory) = trial.usage.memory_mb {
                    row["usualMemoryMb"] = json!(memory);
                }
                row
            })
            .collect()
    }
}
