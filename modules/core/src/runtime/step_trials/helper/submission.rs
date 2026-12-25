//! What a step's helper hands over: looked at first, then proven in a clean
//! container before any of it is kept.

use termloop_domain::{SubmissionAnswer, may_not_be_public};
use termloop_teams_containers::journals::RunJournals;

use super::*;
use crate::runtime::playbook_evaluation::environment_setup::agent::proves_nothing;
use crate::runtime::playbook_evaluation::workspace::proof_run::Unproven;

const SUBMISSIONS_MAX: u32 = 4;
const OVER: &str = "This help is over. Stop.";

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Submission {
    pub(super) way: Option<PlaybookStepWay>,
    #[serde(default)]
    pub(super) ended_for_technical_reason: bool,
    pub(super) environment_lacks: Option<String>,
    pub(super) missing: Option<String>,
    pub(super) proposal: Option<String>,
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
            .or_else(|| super::super::left_out::shows_nothing(way))
    })
}

impl CoreRuntime {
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
}
