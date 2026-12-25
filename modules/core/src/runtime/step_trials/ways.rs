//! How a step is done, as a person or their assistant wrote it.

use super::*;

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
