//! The agent that finds out how a step is best done, after its trial ran.
//!
//! It gets a container of the tracked branch, never the change, and what the
//! run did as quoted text. Its word counts for nothing: the server repeats its
//! commands in a clean container and keeps a way only when all of them work.
//! It has no field for the step's question, answers, rights, or tools; what
//! stands in the way there it can only tell a person.
//!
//! Which trial waits for a helper is in the store, so one goes on after a
//! restart. Which helper runs lives in memory: none outlives the daemon.

use std::collections::HashMap;
use std::sync::Arc;

use termloop_domain::{
    AgentRun, AgentRunActivityKind, ProjectRunEnvironment, STEP_TRIAL_TEXT_MAX_BYTES,
    StepHelpRecord, StepHelpState, SubmissionAnswer, TeamAgentPermission, may_not_be_public,
};
use termloop_invocation::{
    StepHelperCommand, StepHelperContext, StepHelperRun, StepHelperStep, ToldStepWay,
};
use termloop_teams_containers::RunContainer;
use termloop_teams_containers::journals::RunJournals;

use super::*;
use crate::McpPrincipal;
use crate::runtime::playbook_evaluation::environment_setup::agent::proves_nothing;
use crate::runtime::playbook_evaluation::workspace::fixer_lease::FIXER_WORKSPACE_FAILED;
use crate::runtime::playbook_evaluation::workspace::proof_run::{ProofRun, Unproven};
use crate::runtime::playbook_evaluation::workspace::{EvaluationWorkspacePlan, PreparedEvaluation};
use crate::session_launch::{AgentLaunchPlan, AgentMcpRole};
use termloop_domain::AgentLaunchSelection;

const SUBMISSIONS_MAX: u32 = 4;
/// Helpers that may begin for one run without coming to an end.
const BEGUN_MAX: u32 = 3;
/// The pause before a helper that lacks something is tried again.
const WAIT_RETRY_MS: u64 = 60 * 1_000;
/// The same after its container could not be prepared.
const FAILED_RETRY_MS: u64 = 5 * 60 * 1_000;

const NOT_FOUND_OUT: &str = "The agent could not finish this step on the server, and no way around it was found. An admin should look at its run.";
const NEEDS_ENVIRONMENT: &str = "The Project's environment has to be set up again";
const OVER: &str = "This help is over. Stop.";

#[derive(Default)]
pub(crate) struct StepHelpers {
    /// The run each Project's helper is being prepared for.
    preparing: HashMap<String, String>,
    runs: HashMap<String, HelpRun>,
    /// By Project.
    retry_at_epoch_ms: HashMap<String, u64>,
}

struct HelpRun {
    place: Place,
    session_id: String,
    runtime_epoch: u64,
    container: Arc<RunContainer>,
    proof: ProofRun,
    submissions: u32,
    submitting: bool,
}

/// Which trial a helper is for, and which of its runs.
#[derive(Clone, PartialEq, Eq)]
struct Place {
    project_id: String,
    step_id: String,
    action: Option<PlaybookStepTrialAction>,
    of_run: String,
}

impl StepHelpers {
    pub(crate) fn sessions(&self) -> impl Iterator<Item = (&str, &str)> {
        self.runs
            .iter()
            .map(|(id, run)| (id.as_str(), run.session_id.as_str()))
    }

    pub(crate) fn has_session(&self, session_id: &str) -> bool {
        self.sessions().any(|(_, id)| id == session_id)
    }

    pub(crate) fn has_run(&self, run_id: &str) -> bool {
        self.runs.contains_key(run_id)
    }

    fn works_for(&self, project_id: &str) -> bool {
        self.preparing.contains_key(project_id)
            || self
                .runs
                .values()
                .any(|run| run.place.project_id == project_id)
    }
}

/// What a helper needs before its agent starts.
pub struct StepHelpPreparation {
    run_id: String,
    place: Place,
    workspace: EvaluationWorkspacePlan,
}

pub struct PreparedStepHelp {
    run_id: String,
    place: Place,
    prepared: Option<(PreparedEvaluation, ProofRun)>,
}

impl StepHelpPreparation {
    /// What to settle when the preparation itself stops unexpectedly.
    pub fn unprepared(&self) -> PreparedStepHelp {
        PreparedStepHelp {
            run_id: self.run_id.clone(),
            place: self.place.clone(),
            prepared: None,
        }
    }

    /// Blocking: Git and the container. Never call it under the core lock.
    pub fn prepare(self) -> PreparedStepHelp {
        PreparedStepHelp {
            run_id: self.run_id,
            place: self.place,
            prepared: self.workspace.prepare_to_prove().ok(),
        }
    }
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Submission {
    way: Option<PlaybookStepWay>,
    #[serde(default)]
    ended_for_technical_reason: bool,
    environment_lacks: Option<String>,
    missing: Option<String>,
    proposal: Option<String>,
}

/// What became of a call that submits a way.
pub enum StepWayCall {
    Answered(Value),
    /// To be proven outside the core lock, then settled.
    Proves(Box<StepWayProof>),
}

pub struct StepWayProof {
    run_id: String,
    submission: Submission,
    way: PlaybookStepWay,
    proof: ProofRun,
    journals: RunJournals,
    number: u64,
}

pub struct StepWayOutcome(Result<(), Unproven>);

impl StepWayOutcome {
    /// The proof itself stopped unexpectedly.
    pub fn unknown() -> Self {
        Self(Err(Unproven::NotTried))
    }
}

impl StepWayProof {
    /// Blocking, for as long as its commands take.
    pub fn execute(&self) -> StepWayOutcome {
        StepWayOutcome(self.proof.repeats(&self.way))
    }
}

fn answer(status: &str, reason: Option<&str>, output: Option<&str>, left: u32) -> Value {
    let mut answer = json!({ "status": status, "submissionsLeft": left });
    if let Some(reason) = reason {
        answer["reason"] = one_line(reason, 1_000).into();
    }
    if let Some(output) = output {
        answer["output"] = termloop_domain::bounded_excerpt(output, 8_000).into();
    }
    answer
}

/// Why this cannot be kept, seen without running anything.
fn unusable(submission: &Submission) -> Option<String> {
    let texts = [
        &submission.environment_lacks,
        &submission.missing,
        &submission.proposal,
    ];
    let way = submission.way.as_ref();
    if texts
        .into_iter()
        .flatten()
        .chain(way.into_iter().flat_map(PlaybookStepWay::texts))
        .any(|text| may_not_be_public(text))
    {
        return Some(
            "It seems to hold a password, a token, or an e-mail address. Leave that out.".into(),
        );
    }
    let way = way?;
    way.problem().or_else(|| {
        way.commands
            .iter()
            .enumerate()
            .find_map(|(index, command)| {
                proves_nothing(&command.command)
                    .map(|problem| format!("command {}: {problem}", index + 1))
            })
            .or_else(|| super::left_out::shows_nothing(way))
    })
}

impl CoreRuntime {
    /// The one that also works environments out: it has no shell on the server.
    pub(super) fn step_helper_agent(&self) -> Option<AgentLaunchSelection> {
        self.environment_setup_agent()
    }

    /// Where this agent of the step runs its commands, when it does.
    pub(super) fn step_environment(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        action: Option<PlaybookStepTrialAction>,
    ) -> Option<ProjectRunEnvironment> {
        match action.map(|action| action.kind) {
            None => self
                .team_agent(step.team_agent_id.as_deref())
                .filter(|agent| agent.permission == TeamAgentPermission::Run)
                .and_then(|_| self.enabled_run_environment(project_id).ok()),
            Some(PlaybookStepActionKind::PullRequest) => {
                self.environment_for_changes(project_id).ok()
            }
            Some(_) => None,
        }
    }

    fn trial_at(&self, place: &Place) -> Option<(&PlaybookMilestone, &PlaybookStepTrial)> {
        let step = self.step_of(&place.project_id, &place.step_id)?;
        let trial = step.trials.iter().find(|trial| {
            trial.action == place.action
                && trial.state == State::Helping
                && trial.runs.last() == Some(&place.of_run)
        })?;
        Some((step, trial))
    }

    /// Each Project's next trial that waits for a helper, one that holds a
    /// change up first.
    fn trials_that_wait(&self) -> Vec<Place> {
        self.store
            .playbook_configurations()
            .iter()
            .filter(|playbook| !self.step_helpers.works_for(&playbook.project_id))
            .filter_map(|playbook| {
                playbook
                    .milestones
                    .iter()
                    .flat_map(|step| step.trials.iter().map(move |trial| (step, trial)))
                    .filter(|(_, trial)| trial.state == State::Helping)
                    .min_by_key(|(_, trial)| (!trial.technical, trial.since_epoch_ms))
                    .and_then(|(step, trial)| {
                        Some(Place {
                            project_id: playbook.project_id.clone(),
                            step_id: step.id.clone(),
                            action: trial.action,
                            of_run: trial.runs.last()?.clone(),
                        })
                    })
            })
            .collect()
    }

    /// Prepares the helpers whose turn it is, one for each Project at a time.
    /// Whether anything a client shows changed.
    pub fn plan_due_step_helps(&mut self, now: u64) -> (Vec<StepHelpPreparation>, bool) {
        let mut due = Vec::new();
        let mut changed = false;
        for place in self.trials_that_wait() {
            let retry_at = self.step_helpers.retry_at_epoch_ms.get(&place.project_id);
            if retry_at.is_some_and(|at| *at > now) {
                continue;
            }
            let project_id = place.project_id.clone();
            match self.plan_step_help(place, now) {
                Ok(Some(preparation)) => due.push(preparation),
                Ok(None) => changed = true,
                Err(_) => {
                    self.step_helpers
                        .retry_at_epoch_ms
                        .insert(project_id, now.saturating_add(WAIT_RETRY_MS));
                }
            }
        }
        (due, changed)
    }

    /// `None` when no helper can do anything, which settles the trial.
    fn plan_step_help(
        &mut self,
        place: Place,
        now: u64,
    ) -> Result<Option<StepHelpPreparation>, &'static str> {
        if self.environment_is_being_made(&place.project_id) {
            return Err(FIXER_WORKSPACE_FAILED);
        }
        let (step, trial) = self.trial_at(&place).ok_or(FIXER_WORKSPACE_FAILED)?;
        let title = step.title.clone();
        let environment = self
            .step_environment(&place.project_id, step, place.action)
            .filter(|_| trial.begun < BEGUN_MAX && self.step_helper_agent().is_some());
        let Some(environment) = environment else {
            self.conclude(&place, None, Submission::default(), now);
            return Ok(None);
        };
        let run_id = termloop_platform::generate_uuid_v4();
        let workspace =
            self.lease_step_help_workspace(&run_id, &place.project_id, &title, environment)?;
        self.step_helpers
            .preparing
            .insert(place.project_id.clone(), run_id.clone());
        Ok(Some(StepHelpPreparation {
            run_id,
            place,
            workspace,
        }))
    }

    /// When a waiting trial or a running helper is due, for the server's
    /// scheduler.
    pub fn next_step_help_due_epoch_ms(&self) -> Option<u64> {
        let waiting = self.trials_that_wait().into_iter().map(|place| {
            let retry_at = self.step_helpers.retry_at_epoch_ms.get(&place.project_id);
            retry_at.copied().unwrap_or_default()
        });
        let running = self
            .step_helpers
            .runs
            .values()
            .filter(|run| !run.submitting)
            .map(|run| run.container.ends_at_epoch_ms());
        waiting.chain(running).min()
    }

    /// Starts the prepared helper. `None` when it has to wait or is no longer
    /// wanted. The caller launches the plan and reports a launch that failed.
    pub fn settle_step_help(
        &mut self,
        prepared: PreparedStepHelp,
        now: u64,
    ) -> Option<(String, Box<AgentLaunchPlan>)> {
        let PreparedStepHelp {
            run_id,
            place,
            prepared,
        } = prepared;
        if let Some((prepared, _)) = &prepared {
            self.settle_fixer_workspace(&run_id, prepared);
        }
        let preparing = &mut self.step_helpers.preparing;
        let is_current = preparing.get(&place.project_id) == Some(&run_id);
        if is_current {
            preparing.remove(&place.project_id);
        }
        // Turned to another question meanwhile, or its Project is gone.
        if is_current && self.trial_at(&place).is_some() {
            let started = prepared.and_then(|(prepared, proof)| {
                self.start_step_help(&run_id, &place, &prepared, proof, now)
            });
            if let Some(plan) = started {
                return Some((run_id, Box::new(plan)));
            }
            self.note_helper_that_did_not_start(&place, now);
        }
        self.end_fixer_workspace(&run_id);
        None
    }

    /// It counts, so that what never works does not go on for ever.
    fn note_helper_that_did_not_start(&mut self, place: &Place, now: u64) {
        self.step_helpers.retry_at_epoch_ms.insert(
            place.project_id.clone(),
            now.saturating_add(FAILED_RETRY_MS),
        );
        if let Some(trials) = self.changed_trials(place, |trial| trial.begun += 1) {
            let steps = vec![(place.step_id.clone(), trials)];
            let _ = self
                .store
                .keep_step_trials(&self.write_authority, &place.project_id, steps);
        }
    }

    /// The step's trials with this one changed, while it waits for the helper.
    fn changed_trials(
        &self,
        place: &Place,
        change: impl FnOnce(&mut PlaybookStepTrial),
    ) -> Option<Vec<PlaybookStepTrial>> {
        let (step, _) = self.trial_at(place)?;
        let mut trials = step.trials.clone();
        change(
            trials
                .iter_mut()
                .find(|trial| trial.action == place.action)?,
        );
        Some(trials)
    }

    fn start_step_help(
        &mut self,
        run_id: &str,
        place: &Place,
        prepared: &PreparedEvaluation,
        proof: ProofRun,
        now: u64,
    ) -> Option<AgentLaunchPlan> {
        let run = prepared.run.as_ref()?;
        let selection = self.step_helper_agent()?;
        let context = StepHelperContext {
            step: self.told_step(place)?,
            run: self.told_run(place)?,
            known: self.known_way(place),
            checkout_commit: prepared.workspace.commit.clone(),
            run_environment: self.told_run_environment(&place.project_id, run),
        };
        let plan = self
            .plan_step_helper(run_id, &place.project_id, selection.clone(), context)
            .ok()
            .flatten()?;
        let record = StepHelpRecord {
            id: run_id.to_owned(),
            project_id: place.project_id.clone(),
            milestone_id: place.step_id.clone(),
            milestone_title: self.trial_at(place)?.0.title.clone(),
            action: place.action,
            run_id: place.of_run.clone(),
            started_at_epoch_ms: now,
            finished_at_epoch_ms: None,
            state: StepHelpState::Running,
            detail: None,
            commands: None,
        };
        let trials = self.changed_trials(place, |trial| trial.begun += 1);
        // Before the agent starts: a server that stops in it knows that it did.
        self.store
            .keep_step_help(&self.write_authority, record, trials)
            .ok()?;
        self.note_step_helper(&place.project_id, run_id, &selection);
        let (session_id, runtime_epoch) = plan.session_identity();
        self.occupy_evaluation_workspace(run_id, &session_id);
        self.step_helpers.runs.insert(
            run_id.to_owned(),
            HelpRun {
                place: place.clone(),
                session_id,
                runtime_epoch,
                container: run.container.clone(),
                proof,
                submissions: 0,
                submitting: false,
            },
        );
        Some(plan)
    }

    fn told_step(&self, place: &Place) -> Option<StepHelperStep> {
        let step = self.step_of(&place.project_id, &place.step_id)?;
        let action = place.action.and_then(|action| action_of(step, action));
        let instructions = match (
            place.action,
            action.and_then(|action| action.pull_request()),
        ) {
            (None, _) => {
                let mut routines = self.store.tracker_configurations().iter();
                routines
                    .find(|routine| routine.id == step.routine_id)?
                    .prompt
                    .clone()
            }
            (Some(_), action) => action?.instructions.clone(),
        };
        Some(StepHelperStep {
            title: step.title.clone(),
            instructions,
            opens_pull_request: place.action.is_some(),
        })
    }

    /// The way as it stands, whatever it was asked for: it is only a start.
    fn known_way(&self, place: &Place) -> Option<ToldStepWay> {
        let (_, trial) = self.trial_at(place)?;
        Some(ToldStepWay {
            way: trial.way.clone()?,
            usage: trial.usage,
        })
    }

    /// What the run did, from its record and its journal.
    fn told_run(&self, place: &Place) -> Option<StepHelperRun> {
        let (_, trial) = self.trial_at(place)?;
        let (run, outcome, said) = if place.action.is_some() {
            let action = self.action_run(&place.of_run)?;
            let work = action
                .work
                .as_ref()
                .and_then(|work| self.agent_work_record(&work.id))?;
            let said = work.detail.clone().or(work.summary.clone());
            (
                AgentRun::Work(work),
                json!(work.state),
                said.unwrap_or_default(),
            )
        } else {
            let mut checks = self.store.playbook_evaluations().iter();
            let check = checks.find(|run| run.id == place.of_run)?;
            (
                AgentRun::Check(check),
                json!(check.outcome),
                check.evidence.clone(),
            )
        };
        let commands = self
            .run_activity(run)
            .into_iter()
            .flat_map(|activity| activity.entries)
            .filter(|entry| entry.kind == AgentRunActivityKind::Command)
            .filter_map(|entry| {
                Some(StepHelperCommand {
                    command: entry.text?,
                    seconds: seconds(entry.at_epoch_ms, entry.finished_at_epoch_ms),
                    exit_code: entry.exit_code,
                    output: entry.output.unwrap_or_default(),
                })
            })
            .collect();
        Some(StepHelperRun {
            outcome: outcome.as_str().unwrap_or_default().to_owned(),
            technical: trial.technical,
            said,
            seconds: trial.usage.seconds,
            commands,
        })
    }

    pub(crate) fn step_helper_may_start(
        &self,
        run_id: &str,
        session_id: &str,
        runtime_epoch: u64,
    ) -> bool {
        self.step_helpers.runs.get(run_id).is_some_and(|run| {
            run.session_id == session_id
                && run.runtime_epoch == runtime_epoch
                && self.help_is_wanted(run)
        })
    }

    /// Whether everything that let this helper start still holds.
    fn help_is_wanted(&self, run: &HelpRun) -> bool {
        self.trial_at(&run.place)
            .and_then(|(step, _)| {
                self.step_environment(&run.place.project_id, step, run.place.action)
            })
            .is_some_and(|environment| environment.lets_go_on(run.container.environment()))
    }

    /// The caller's own helper. The token decides which one it is.
    fn authenticated_step_help(&self, token: &str) -> Option<(McpPrincipal, &HelpRun)> {
        let principal = self.mcp_authorizer.authenticate(token).ok()?;
        let AgentMcpRole::StepHelper { run_id } = principal.role() else {
            return None;
        };
        let run = self.step_helpers.runs.get(run_id)?;
        (self.change_run_is_live(&principal, run_id, &run.session_id, run.runtime_epoch)
            && self.help_is_wanted(run))
        .then_some((principal, run))
    }

    fn step_help_of(&self, token: &str) -> Option<String> {
        let (principal, _) = self.authenticated_step_help(token)?;
        match principal.role() {
            AgentMcpRole::StepHelper { run_id } => Some(run_id.clone()),
            _ => None,
        }
    }

    pub(crate) fn step_helper_container(&self, token: &str) -> Option<Arc<RunContainer>> {
        let (_, run) = self.authenticated_step_help(token)?;
        Some(run.container.clone())
    }

    /// Whether the caller is a helper at all.
    pub(crate) fn end_step_help_over_disk_limit(&mut self, token: &str) -> bool {
        let Some(run_id) = self.step_help_of(token) else {
            return false;
        };
        let now = termloop_platform::current_epoch_ms();
        let over = self.step_helpers.runs[&run_id]
            .container
            .is_over_disk_budget();
        if over {
            self.finish_step_help(
                &run_id,
                None,
                Submission::default(),
                Err("It used more disk space than the Project allows."),
                now,
            );
        }
        true
    }

    /// Takes what a helper hands over. A way with commands is proven first.
    pub fn plan_step_way(&mut self, token: &str, params: Value) -> Result<StepWayCall, CoreError> {
        let run_id = self
            .step_help_of(token)
            .ok_or(CoreError::CapabilityDenied)?;
        let submission: Submission = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("way of a step".into()))?;
        let now = termloop_platform::current_epoch_ms();
        let run = self
            .step_helpers
            .runs
            .get_mut(&run_id)
            .ok_or(CoreError::CapabilityDenied)?;
        let left = SUBMISSIONS_MAX.saturating_sub(run.submissions);
        let refused = |reason: &str| {
            Ok(StepWayCall::Answered(answer(
                "refused",
                Some(reason),
                None,
                left,
            )))
        };
        if run.submitting {
            return refused("Another submission is being tried. Wait for its answer.");
        }
        // It costs none: nothing ran for it.
        if let Some(problem) = unusable(&submission) {
            return refused(&problem);
        }
        let place = run.place.clone();
        let silent = submission
            .way
            .as_ref()
            .zip(self.known_way(&place))
            .and_then(|(way, known)| way.leaves_out_in_silence(&known.way));
        if let Some(problem) = silent {
            return refused(&problem);
        }
        if let Some(lacks) = &submission.environment_lacks {
            let asked_before = self
                .trial_at(&place)
                .is_none_or(|(_, trial)| trial.asked_for_setup);
            if !asked_before && self.set_up_environment_with(&place.project_id, lacks) {
                self.wait_for_the_setup(&run_id, &submission, now);
                return Ok(StepWayCall::Answered(answer("noted", None, None, 0)));
            }
            if submission.way.is_none() && submission.missing.is_none() {
                return refused(
                    "The environment cannot be set up anew for this. Find another way, or say in missing what a person has to do.",
                );
            }
        }
        let way = submission.way.clone().filter(|way| !way.is_empty());
        let has_commands = way.as_ref().is_some_and(|way| !way.commands.is_empty());
        let Some(way) = way.filter(|_| has_commands) else {
            // Words alone get past nothing that stopped the run.
            let way = submission.way.clone().filter(|way| !way.is_empty());
            let is_technical = submission.ended_for_technical_reason
                || self
                    .trial_at(&place)
                    .is_some_and(|(_, trial)| trial.technical);
            if is_technical && submission.missing.is_none() {
                return refused(
                    "The run ended for a technical reason: give commands that get past it, or say in missing what a person has to do.",
                );
            }
            self.finish_step_help(&run_id, way, submission, Ok(()), now);
            return Ok(StepWayCall::Answered(answer("noted", None, None, 0)));
        };
        let journals = self.playbook_evaluation.journals().clone();
        let shown = way
            .commands
            .iter()
            .map(|command| command.command.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let number = journals.submission_begins(&run_id, &shown);
        let seen_in = self
            .step_helpers
            .runs
            .get(&run_id)
            .map(|run| self.environment_identity(run.container.environment()));
        let run = self
            .step_helpers
            .runs
            .get_mut(&run_id)
            .ok_or(CoreError::CapabilityDenied)?;
        let seen_at_commit = Some(run.proof.commit().to_owned());
        run.submitting = true;
        run.submissions += 1;
        Ok(StepWayCall::Proves(Box::new(StepWayProof {
            proof: run.proof.clone(),
            run_id,
            submission,
            // Said by the server alone.
            way: PlaybookStepWay {
                seen_at_commit,
                seen_at_epoch_ms: Some(now),
                seen_in,
                ..way
            },
            journals,
            number,
        })))
    }

    /// Takes the outcome of a proof and says what the helper is answered.
    pub fn settle_step_way(&mut self, proof: &StepWayProof, outcome: StepWayOutcome) -> Value {
        let now = termloop_platform::current_epoch_ms();
        let ends = |answer, reason: Option<&str>, output: Option<&str>| {
            proof
                .journals
                .submission_ends(&proof.run_id, proof.number, answer, reason, output);
        };
        let wanted = self
            .step_helpers
            .runs
            .get(&proof.run_id)
            .is_some_and(|run| self.help_is_wanted(run));
        let Some(run) = self.step_helpers.runs.get_mut(&proof.run_id) else {
            ends(SubmissionAnswer::Refused, Some(OVER), None);
            return answer("refused", Some(OVER), None, 0);
        };
        run.submitting = false;
        let left = SUBMISSIONS_MAX.saturating_sub(run.submissions);
        if !wanted {
            // Its end is recorded on the next pass.
            ends(SubmissionAnswer::Refused, Some(OVER), None);
            return answer("refused", Some(OVER), None, 0);
        }
        match outcome.0 {
            Ok(()) => {
                ends(SubmissionAnswer::Accepted, None, None);
                self.finish_step_help(
                    &proof.run_id,
                    Some(proof.way.clone()),
                    proof.submission.clone(),
                    Ok(()),
                    now,
                );
                answer("saved", None, None, 0)
            }
            Err(unproven) => {
                let (reason, output) = match unproven {
                    Unproven::NotTried => (
                        "The server could not try it in a clean container now. Submit it again."
                            .to_owned(),
                        None,
                    ),
                    Unproven::Failed { reason, output } => (reason, output),
                };
                ends(SubmissionAnswer::Refused, Some(&reason), output.as_deref());
                if left == 0 {
                    let submission = Submission {
                        way: None,
                        ..proof.submission.clone()
                    };
                    self.finish_step_help(
                        &proof.run_id,
                        None,
                        submission,
                        Err("What it found did not work in a clean container."),
                        now,
                    );
                }
                answer("refused", Some(&reason), output.as_deref(), left)
            }
        }
    }

    pub fn fail_step_help_launch(&mut self, run_id: &str, now: u64) {
        let Some(run) = self.let_go_of_step_help(run_id) else {
            return;
        };
        self.step_helpers
            .retry_at_epoch_ms
            .insert(run.place.project_id, now.saturating_add(FAILED_RETRY_MS));
        self.end_help_record(
            run_id,
            Err("The helper could not start on the server."),
            now,
        );
    }

    /// Ends every helper whose agent is gone, whose time is over, or whose
    /// step asks something else now. Whether any ended.
    pub fn end_finished_step_helps(&mut self, now: u64) -> bool {
        let ended = self
            .step_helpers
            .runs
            .iter()
            .filter(|(_, run)| !run.submitting)
            .filter_map(|(id, run)| {
                let exited = self.store.sessions().iter().any(|session| {
                    session.id == run.session_id
                        && (session.lifecycle_state != "running"
                            || session.runtime_epoch != run.runtime_epoch)
                });
                let reason = if !self.help_is_wanted(run) {
                    None
                } else if now >= run.container.ends_at_epoch_ms() {
                    Some("It ran out of time.")
                } else if exited {
                    Some("It ended without saying what it found.")
                } else {
                    return None;
                };
                Some((id.clone(), reason))
            })
            .collect::<Vec<_>>();
        let any = !ended.is_empty();
        for (id, reason) in ended {
            if let Some(reason) = reason {
                self.finish_step_help(&id, None, Submission::default(), Err(reason), now);
            } else if self.let_go_of_step_help(&id).is_some() {
                // Where the trial still waits, another helper begins.
                let changed = "The step or the Project's environment changed meanwhile.";
                self.end_help_record(&id, Err(changed), now);
            }
        }
        any
    }

    /// Its Session and workspace are then swept like an evaluator's.
    fn let_go_of_step_help(&mut self, run_id: &str) -> Option<HelpRun> {
        let run = self.step_helpers.runs.remove(run_id)?;
        self.mcp_authorizer.remove(&run.session_id);
        self.pending_agent_forks.remove(&run.session_id);
        Some(run)
    }

    fn end_help_record(&mut self, run_id: &str, ended: Result<(), &str>, now: u64) {
        let commands = self.noted_run_commands(run_id);
        let Some(record) = self
            .store
            .step_helps()
            .iter()
            .find(|help| help.id == run_id && help.state == StepHelpState::Running)
            .cloned()
        else {
            return;
        };
        let record = StepHelpRecord {
            finished_at_epoch_ms: Some(now.max(record.started_at_epoch_ms)),
            state: if ended.is_ok() {
                StepHelpState::Succeeded
            } else {
                StepHelpState::Failed
            },
            detail: ended.err().map(str::to_owned).or(record.detail),
            commands,
            ..record
        };
        let _ = self
            .store
            .keep_step_help(&self.write_authority, record, None);
    }

    /// Ends the helper and with it what its trial waited for.
    fn finish_step_help(
        &mut self,
        run_id: &str,
        way: Option<PlaybookStepWay>,
        submission: Submission,
        ended: Result<(), &str>,
        now: u64,
    ) {
        if let Some(run) = self.let_go_of_step_help(run_id) {
            self.end_help_record(run_id, ended, now);
            self.conclude(&run.place, way, submission, now);
        }
    }

    /// The Project's own setup goes to work; a helper begins again after it.
    fn wait_for_the_setup(&mut self, run_id: &str, submission: &Submission, now: u64) {
        let Some(run) = self.let_go_of_step_help(run_id) else {
            return;
        };
        self.end_help_record(run_id, Ok(()), now);
        let detail = submission
            .environment_lacks
            .as_deref()
            .map(|lacks| sentence(&format!("{NEEDS_ENVIRONMENT}: {lacks}"), NEEDS_ENVIRONMENT));
        let known = self
            .store
            .step_helps()
            .iter()
            .find(|help| help.id == run_id);
        let Some(record) = known.cloned() else {
            return;
        };
        let trials = self.changed_trials(&run.place, |trial| {
            trial.asked_for_setup = true;
            trial.begun = 0;
        });
        let record = StepHelpRecord { detail, ..record };
        let _ = self
            .store
            .keep_step_help(&self.write_authority, record, trials);
    }

    /// Decides what comes of the trial now that its helper is done. Only here
    /// a way is kept, and only here a step runs again for a trial.
    fn conclude(
        &mut self,
        place: &Place,
        way: Option<PlaybookStepWay>,
        submission: Submission,
        now: u64,
    ) {
        let Some((step, trial)) = self.trial_at(place) else {
            return;
        };
        let step = step.clone();
        let text = |text: Option<String>| {
            text.map(|text| one_line(&text, STEP_TRIAL_TEXT_MAX_BYTES))
                .filter(|text| !text.is_empty())
        };
        let found_a_way = way.as_ref().is_some_and(|way| !way.commands.is_empty());
        // Nobody proved again what it leaves out, so that comes back.
        let known = if self.is_to_be_seen_again(&place.project_id, &step, trial, now) {
            trial.way.clone().map(PlaybookStepWay::with_all_tests)
        } else {
            trial.way.clone()
        };
        let mut trial = PlaybookStepTrial {
            technical: trial.technical
                || (submission.ended_for_technical_reason && self.was_a_no(place)),
            way: way.or(known).filter(|way| !way.is_empty()),
            proposal: text(submission.proposal),
            missing: None,
            since_epoch_ms: now,
            begun: 0,
            ..trial.clone()
        };
        let missing = text(submission.missing);
        let repeats = trial.technical && found_a_way && self.trial_may_run_again(&step, &trial);
        if repeats {
            trial.state = State::Running;
            if trial.action.is_some() {
                // An action keeps its run, so it is counted at once.
                trial.runs.push(place.of_run.clone());
            } else {
                trial.repeats = true;
            }
        } else if trial.technical && !found_a_way {
            trial.state = State::Failed;
            trial.missing = missing.or_else(|| Some(NOT_FOUND_OUT.into()));
        } else {
            // What it learnt is there for the next change.
            trial.state = State::Done;
            trial.technical = false;
        }
        let was_technical = repeats || trial.state == State::Failed;
        let Some(trials) = self.changed_trials(place, |known| *known = trial.clone()) else {
            return;
        };
        let steps = vec![(place.step_id.clone(), trials)];
        if self
            .store
            .keep_step_trials(&self.write_authority, &place.project_id, steps)
            .is_err()
        {
            return;
        }
        if let (true, None, Some(task_id)) = (was_technical, trial.action, &trial.task_id) {
            // It was held while the helper looked.
            self.tracker_runtime
                .release_step_task(&step.routine_id, task_id);
        }
        if repeats {
            self.run_step_again(&place.project_id, &step, &trial, now);
        }
    }

    /// Whether the run a helper calls technical ended without a yes.
    fn was_a_no(&self, place: &Place) -> bool {
        place.action.is_none()
            && self.store.playbook_evaluations().iter().any(|run| {
                run.id == place.of_run && matches!(run.outcome, Outcome::Blocked | Outcome::Failed)
            })
    }
}
