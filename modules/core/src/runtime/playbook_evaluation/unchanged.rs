//! A step whose agent did not pass a Task is looked at again on its own
//! cadence and whenever GitHub reports something about the pull request. That
//! must not cost an agent run when nothing the answer depends on changed:
//! then the answer stands and no agent starts.
//!
//! What counts is the commit, the pull request's own text, what CI reported,
//! the review feedback, its state and review decision, the step as it is
//! configured, and the agent. Where the base branch stands does not: on a busy
//! repository it moves all day, and GitHub recomputes every open pull request
//! each time. What could not be read this time is no change either.
//!
//! An answer that waits for something none of this shows is asked again after
//! `WATCHED_WAIT_FALLBACK_DELAY_MS`, so it cannot get stuck.
//!
//! An agent with outside tools answers from something GitHub never reports. Its
//! "not yet" and its "could not look" stand only until the step's next look.
//!
//! What an answer was given for is stored with it, as hashes, so it stands
//! across a daemon restart too. Which noes wait for a fixer is not stored:
//! after a restart those are asked once more.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use serde_json::{Value, json};
use termloop_domain::{
    PlaybookAnsweredFor, PlaybookStepEvaluator, PlaybookStepProgress, PlaybookStepVerdict,
    PlaybookWaitingOn, PlaybookWaitingOnKind,
};
use termloop_invocation::{
    PlaybookEvaluatorCheckoutReason, PlaybookEvaluatorCiResults, PlaybookEvaluatorCiState,
    PlaybookEvaluatorTaskContext, PlaybookPullRequest, PlaybookReviewFeedback,
};

use super::PlaybookEvaluation;
use crate::companion_integrations::playbook_runtime::{
    DUE_MIN_SPACING_MS, WATCHED_WAIT_FALLBACK_DELAY_MS, repeated_answer_delay_ms,
};
use crate::companion_integrations::tracker_runtime::StewardRoutineClaim;
use crate::{CoreError, CoreRuntime};

/// What one run is given to answer from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AnswerFacts(PlaybookAnsweredFor);

/// What a step's stored answer was given for.
pub(crate) struct AnsweredStep {
    decided_at_epoch_ms: u64,
    facts: AnswerFacts,
}

/// By Task and step.
pub(super) type AnsweredSteps = HashMap<(String, String), AnsweredStep>;

fn answered_step(answer: &PlaybookStepProgress) -> Option<((String, String), AnsweredStep)> {
    let facts = answer
        .answered_for
        .clone()
        .filter(|_| answer.verdict != PlaybookStepVerdict::Passed)?;
    Some((
        (answer.task_id.clone(), answer.milestone_id.clone()),
        AnsweredStep {
            decided_at_epoch_ms: answer.decided_at_epoch_ms,
            facts: AnswerFacts(facts),
        },
    ))
}

pub(crate) fn hashed(value: &impl std::fmt::Debug) -> u64 {
    let mut hasher = DefaultHasher::new();
    format!("{value:?}").hash(&mut hasher);
    hasher.finish()
}

impl AnswerFacts {
    /// `agent` is everything else that decides who answers and how.
    pub(crate) fn of(
        context: &PlaybookEvaluatorTaskContext,
        agent: &impl std::fmt::Debug,
        assignment: &Value,
    ) -> Self {
        use PlaybookEvaluatorCheckoutReason as Reason;
        let follows_branch = matches!(context.checkout.reason, Reason::TrackedBranchTip { .. });
        let reports = assignment["step"]["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|task| &task["agentReport"])
            .collect::<Vec<_>>();
        // The setup's output and the cache differ between equal runs.
        let environment = context.run_environment.as_ref().map(|environment| {
            (
                environment.network,
                &environment.allowed_hosts,
                environment
                    .setup
                    .iter()
                    .map(|setup| (&setup.command, setup.outcome))
                    .collect::<Vec<_>>(),
            )
        });
        let question = hashed(&(
            (!follows_branch).then_some(&context.checkout.commit),
            &context.checkout.reason,
            &context.milestone_title,
            &context.complete_when,
            &context.task_brief,
            &context.team_agent,
            environment,
            context.reading_only,
            agent,
            reports,
        ));
        let ci_results = match &context.ci_results {
            PlaybookEvaluatorCiResults::Unavailable => None,
            PlaybookEvaluatorCiResults::NoneReported => Some(hashed(&"none")),
            PlaybookEvaluatorCiResults::Reported { checks, .. } => {
                use PlaybookEvaluatorCiState as State;
                let mut checks = checks
                    .iter()
                    .map(|check| {
                        // A check that starts has said nothing new yet.
                        let state = match check.state {
                            State::Queued | State::Running => State::Pending,
                            state => state,
                        };
                        (&check.name, state)
                    })
                    .collect::<Vec<_>>();
                checks.sort_unstable();
                Some(hashed(&checks))
            }
        };
        Self(PlaybookAnsweredFor {
            question,
            pull_request: match &context.pull_request {
                PlaybookPullRequest::Unavailable => None,
                read => Some(hashed(read)),
            },
            ci_results,
            // Whether it conflicts follows the base branch.
            review_feedback: match &context.review_feedback {
                Some(PlaybookReviewFeedback::Read { items, .. }) => Some(hashed(items)),
                Some(PlaybookReviewFeedback::Unavailable) | None => None,
            },
            standing: None,
            follows_branch,
            asks_outside: context
                .team_agent
                .as_ref()
                .is_some_and(|agent| !agent.outside_tools.is_empty()),
        })
    }

    /// Whether only another look outside can change this answer: nothing
    /// found yet, or a source that could not be read.
    fn waits_for_another_look(
        &self,
        verdict: PlaybookStepVerdict,
        waiting_on: Option<&PlaybookWaitingOn>,
    ) -> bool {
        self.0.asks_outside
            && match verdict {
                PlaybookStepVerdict::Passed => false,
                PlaybookStepVerdict::Waiting => true,
                PlaybookStepVerdict::Blocked => waiting_on
                    .is_some_and(|waiting| waiting.kind == PlaybookWaitingOnKind::Connector),
            }
    }

    /// Whether `now` holds nothing that this did not.
    fn still_hold(&self, now: &Self) -> bool {
        let same = |then: Option<u64>, now: Option<u64>| now.is_none() || now == then;
        self.0.question == now.0.question
            && same(self.0.pull_request, now.0.pull_request)
            && same(self.0.ci_results, now.0.ci_results)
            && same(self.0.review_feedback, now.0.review_feedback)
            // Read at another time than the rest, so one that was not known
            // when the answer was given is no news.
            && (self.0.standing.is_none() || same(self.0.standing, now.0.standing))
    }
}

/// Until when an unchanged answer stands; `None` until something changes.
fn stands_until(answer: &PlaybookStepProgress, facts: &AnswerFacts) -> Option<u64> {
    if let Some(until) = next_look(answer, facts) {
        return Some(until);
    }
    // Only a no about the change itself waits for nothing but the change.
    let about_the_change = answer.verdict == PlaybookStepVerdict::Blocked
        && !facts.0.follows_branch
        && answer
            .waiting_on
            .as_ref()
            .is_none_or(|waiting| waiting.kind == PlaybookWaitingOnKind::AgentWork);
    let slow = (!about_the_change).then(|| {
        answer
            .decided_at_epoch_ms
            .saturating_add(WATCHED_WAIT_FALLBACK_DELAY_MS)
    });
    slow.into_iter().chain(answer.due_at_epoch_ms).min()
}

/// When an answer that waits for another look outside is asked again: after
/// the wait it was recorded with, or at the time the agent named, and never
/// sooner because GitHub reports something else.
fn next_look(answer: &PlaybookStepProgress, facts: &AnswerFacts) -> Option<u64> {
    if !facts.waits_for_another_look(answer.verdict, answer.waiting_on.as_ref()) {
        return None;
    }
    let decided = answer.decided_at_epoch_ms;
    let after = decided.saturating_add(answer.backoff_delay_ms?);
    Some(
        answer
            .due_at_epoch_ms
            .filter(|due| *due > decided)
            .map_or(after, |due| {
                after.min(due.max(decided.saturating_add(DUE_MIN_SPACING_MS)))
            }),
    )
}

impl CoreRuntime {
    /// Whether the check's agent has to look outside again to answer
    /// otherwise, so no watch of TermLoop's own replaces asking it.
    pub(crate) fn check_waits_for_another_look(
        &self,
        check_id: &str,
        verdict: PlaybookStepVerdict,
        waiting_on: Option<&PlaybookWaitingOn>,
    ) -> bool {
        self.playbook_evaluation
            .evaluations
            .get(check_id)
            .and_then(|evaluation| evaluation.facts.as_ref())
            .is_some_and(|facts| facts.waits_for_another_look(verdict, waiting_on))
    }

    /// `facts` with the state and review decision of the Task's pull requests
    /// and the step as it is configured.
    pub(crate) fn complete_answer_facts(
        &self,
        mut facts: AnswerFacts,
        claim: &StewardRoutineClaim,
        task_id: &str,
    ) -> AnswerFacts {
        let step = claim
            .capability
            .as_ref()
            .and_then(|capability| self.claimed_step_milestone(capability));
        facts.0.question = hashed(&(facts.0.question, step));
        facts.0.standing = self
            .pull_request_standing(task_id)
            .map(|standing| hashed(&standing));
        facts
    }

    /// What the answer of this check is given for, to be stored with it.
    pub(crate) fn answered_for(&self, check_id: &str) -> Option<PlaybookAnsweredFor> {
        let evaluation = self.playbook_evaluation.evaluations.get(check_id)?;
        evaluation.facts.as_ref().map(|facts| facts.0.clone())
    }

    /// What each stored answer was given for; read from the stored answers
    /// once, when the daemon starts.
    fn answered_steps(&mut self) -> &mut AnsweredSteps {
        let store = &self.store;
        self.playbook_evaluation
            .answered_steps
            .get_or_insert_with(|| {
                store
                    .playbook_step_progress()
                    .iter()
                    // Its fixer is started by the answer, and that it still
                    // had to be is not known any more.
                    .filter(|answer| {
                        answer.verdict != PlaybookStepVerdict::Blocked
                            || !store.playbook_configurations().iter().any(|playbook| {
                                playbook.milestones.iter().any(|milestone| {
                                    milestone.routine_id == answer.routine_id
                                        && milestone.fixer_team_agent_id.is_some()
                                })
                            })
                    })
                    .filter_map(answered_step)
                    .collect()
            })
    }

    /// Keeps what the answer this evaluation just gave was about.
    pub(super) fn remember_answered_step(&mut self, evaluation: &PlaybookEvaluation) {
        let answers = self.store.playbook_step_progress();
        let stored = answers
            .iter()
            .map(|answer| (answer.task_id.clone(), answer.milestone_id.clone()))
            .collect::<HashSet<_>>();
        let answered = answers
            .iter()
            .find(|answer| {
                answer.task_id == evaluation.task_id
                    && answer.routine_id == evaluation.capability.tracker_id
            })
            .and_then(answered_step);
        let steps = self.answered_steps();
        steps.retain(|step, _| stored.contains(step));
        steps.extend(answered);
    }

    /// Something these Tasks wait for changed where the facts do not show it.
    pub(crate) fn forget_answered_steps(&mut self, task_ids: &[String]) {
        self.answered_steps()
            .retain(|(task_id, _), _| !task_ids.contains(task_id));
    }

    /// Lets the step's answer stand when nothing in `facts` is new to it, and
    /// answers the claim without an agent. Never when a person asked for this
    /// check. Otherwise an agent starts, and until it answers nothing is
    /// known: one that ends without an answer is retried as ever.
    pub(crate) fn keep_unchanged_answer(
        &mut self,
        claim: &StewardRoutineClaim,
        task_id: &str,
        facts: &AnswerFacts,
        now_epoch_ms: u64,
    ) -> Result<Option<Value>, CoreError> {
        let Some(capability) = claim.capability.as_ref() else {
            return Ok(None);
        };
        let Some(milestone) = self.claimed_step_milestone(capability).cloned() else {
            return Ok(None);
        };
        let key = (task_id.to_owned(), milestone.id.clone());
        let Some(mut kept) = self.answered_steps().remove(&key) else {
            return Ok(None);
        };
        let Some(mut answer) = self
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| {
                answer.task_id == task_id
                    && answer.milestone_id == milestone.id
                    && answer.verdict != PlaybookStepVerdict::Passed
                    && answer.decided_at_epoch_ms == kept.decided_at_epoch_ms
            })
            .cloned()
        else {
            return Ok(None);
        };
        let until = stands_until(&answer, facts);
        if !kept.facts.still_hold(facts)
            || until.is_some_and(|until| until <= now_epoch_ms)
            || self.step_run_now_covers(&capability.tracker_id, task_id)
        {
            return Ok(None);
        }
        let configuration = self.validate_current_check(capability, now_epoch_ms)?;
        if let Some(next) = next_look(&answer, facts) {
            // Its wait goes on; being nudged meanwhile does not lengthen it.
            answer.next_attempt_at_epoch_ms = Some(next);
        } else {
            let delay = repeated_answer_delay_ms(
                &milestone,
                Some(&answer),
                answer.verdict,
                PlaybookStepEvaluator::Routine,
            );
            let next = now_epoch_ms.saturating_add(delay);
            answer.backoff_delay_ms = Some(delay);
            answer.next_attempt_at_epoch_ms = Some(until.map_or(next, |until| next.min(until)));
        }
        kept.facts.0.standing = kept.facts.0.standing.or(facts.0.standing);
        answer.answered_for = Some(kept.facts.0.clone());
        self.store
            .record_playbook_step_progress(
                &self.write_authority,
                &capability.project_id,
                vec![answer],
                self.store.revision(),
            )
            .map_err(crate::store_error)?;
        self.answered_steps().insert(key, kept);
        self.finish_steward_step_check(capability, now_epoch_ms, &configuration);
        Ok(Some(json!({"status": "idle"})))
    }
}

#[cfg(test)]
pub(crate) mod tests;
