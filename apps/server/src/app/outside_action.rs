//! Agents that do something outside TermLoop once a step is answered, and
//! the list of the tools an admin can let them use.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use termloop_contract::current as protocol;
use termloop_core::session_launch::AgentLaunchPlan;
use termloop_core::{
    CommitAuthorLookup, CoreError, OutsideToolReading, OutsideToolReadingFailure,
    RepositoryActionPreparation,
};
use tokio::sync::Mutex;

use super::AppState;

/// The only tool of its agent.
pub(super) const REPORT_TOOL: &str = "outside_action_report";
/// How long one look at the agent's account answers for.
const READING_KEPT: Duration = Duration::from_secs(5 * 60);
const SKILLS_MAX: usize = 500;
const SKILL_NAME_MAX_CHARS: usize = 200;
const SKILL_DESCRIPTION_MAX_CHARS: usize = 300;

/// Ends the runs that are over and starts the ones whose turn it is.
pub(super) async fn advance(state: &AppState) {
    // The process that answered may still write the conversation an action
    // goes on with.
    let waits = state.core.lock().await.waits_for_an_ending_evaluator();
    if waits {
        super::playbook_evaluation::reap_obsolete_evaluators(state).await;
    }
    let lookups;
    let (changed, due, preparations) = {
        let mut core = state.core.lock().await;
        let now = termloop_platform::current_epoch_ms();
        let ended = core.end_finished_outside_actions(now);
        let (due, changed) = core.plan_due_outside_actions(now);
        lookups = core.take_commit_author_lookups();
        if core.take_wanted_outside_services() {
            tokio::spawn(look_for_waiting_actions(state.clone()));
        }
        let preparations = core.take_repository_action_preparations();
        (ended || changed, due, preparations)
    };
    for lookup in lookups {
        tokio::spawn(look_up_author(state.clone(), lookup));
    }
    if changed {
        super::playbook_fixer::invalidate(state).await;
    }
    for (run_id, plan) in due {
        tokio::spawn(launch(state.clone(), run_id, plan));
    }
    for preparation in preparations {
        tokio::spawn(launch_with_repository(state.clone(), preparation));
    }
}

/// Prepares the checkout first: Git and GitHub, without the core lock.
async fn launch_with_repository(state: AppState, preparation: RepositoryActionPreparation) {
    let unprepared = preparation.unprepared();
    let prepared = tokio::task::spawn_blocking(move || preparation.prepare())
        .await
        .unwrap_or(unprepared);
    let settled = state
        .core
        .lock()
        .await
        .settle_repository_action(prepared, termloop_platform::current_epoch_ms());
    super::playbook_fixer::invalidate(&state).await;
    match settled {
        Some((run_id, plan)) => launch(state, run_id, plan).await,
        None => state.tracker_runtime_wake.notify_one(),
    }
}

/// Asks GitHub how a run's developer signs commits, then lets the run start.
async fn look_up_author(state: AppState, lookup: CommitAuthorLookup) {
    let run_id = lookup.run_id().to_owned();
    let author = tokio::task::spawn_blocking(move || lookup.execute())
        .await
        .unwrap_or_default();
    state.core.lock().await.note_commit_author(&run_id, author);
    state.tracker_runtime_wake.notify_one();
}

/// Whoever waits for a look at the account waits for one at a time: a second
/// one started meanwhile takes the first one's outcome.
async fn look_for_waiting_actions(state: AppState) {
    let asked = Instant::now();
    note_services(&state, &[], asked).await;
    state.tracker_runtime_wake.notify_one();
}

/// Tells core what the agent's account has now, for a run or an answer that
/// needs it. A look that ended after `since` is new enough; an older one only
/// while it has all of `needed`. It takes up to `READING_BOUND` of core.
pub(super) async fn note_services(state: &AppState, needed: &[String], since: Instant) {
    let last = state.outside_tools.lock().await.clone();
    let reading = match last {
        Some(reading)
            if reading.finished >= since
                || (!needed.is_empty()
                    && reading.finished.elapsed() < READING_KEPT
                    && reading
                        .outcome
                        .as_ref()
                        .is_ok_and(|reading| reading.has_services(needed))) =>
        {
            reading
        }
        _ => current_reading(state, true).await,
    };
    state
        .core
        .lock()
        .await
        .note_outside_services(reading.outcome, reading.checked_at_epoch_ms);
}

async fn launch(state: AppState, run_id: String, mut plan: Box<AgentLaunchPlan>) {
    // Before anything starts: afterwards nobody could tell whether it acted.
    let looked = tokio::task::spawn_blocking(move || {
        let lost = plan.let_go_of_lost_conversation();
        (plan, lost)
    })
    .await;
    let launched = match looked {
        Ok((plan, lost)) => {
            if lost {
                let mut core = state.core.lock().await;
                core.note_lost_step_conversation(&run_id);
            }
            super::agent_launch::execute_agent_launch(&state, *plan)
                .await
                .map(|_| ())
        }
        Err(error) => Err(CoreError::Terminal(error.to_string())),
    };
    if let Err(error) = launched {
        tracing::warn!(%error, "an agent that acts outside could not start");
        state
            .core
            .lock()
            .await
            .fail_outside_action_launch(&run_id, termloop_platform::current_epoch_ms());
        super::playbook_fixer::invalidate(&state).await;
    }
    state.tracker_runtime_wake.notify_one();
}

pub(super) async fn report(
    token: &str,
    report: Value,
    state: &AppState,
) -> Result<Value, CoreError> {
    let result = state.core.lock().await.report_outside_action(
        token,
        report,
        termloop_platform::current_epoch_ms(),
    )?;
    super::playbook_fixer::invalidate(state).await;
    state.tracker_runtime_wake.notify_one();
    Ok(result)
}

/// The last look at the agent's account. Whoever looks holds the lock, so
/// there is one start of the agent at a time.
pub(super) type LastReading = Arc<Mutex<Option<Reading>>>;

#[derive(Clone)]
pub(super) struct Reading {
    account_name: Option<String>,
    outcome: Result<OutsideToolReading, OutsideToolReadingFailure>,
    checked_at_epoch_ms: u64,
    finished: Instant,
}

/// `outsideTool.list`: reads the account only for a caller that asks, and
/// not again for a few minutes unless it asks for that.
pub(super) async fn list(params: Value, state: &AppState) -> Result<Value, CoreError> {
    let params = serde_json::from_value::<protocol::OutsideToolListParams>(params)
        .expect("validated outside tool list params");
    let reading_state = state.clone();
    let refresh = params.refresh == Some(true);
    // Its own task: a caller that leaves does not free the lock while the
    // agent still runs.
    let reading = tokio::spawn(async move { current_reading(&reading_state, refresh).await });
    let skills = skills(state);
    let (reading, skills) = tokio::join!(reading, skills);
    let reading =
        reading.map_err(|_| CoreError::Terminal("reading the agent's tools stopped".into()))?;
    let mut result = {
        let core = state.core.lock().await;
        let mut result = core.allowed_outside_tools();
        result["allowedServices"] = core.allowed_outside_services();
        result
    };
    result["skills"] = skills;
    result["checkedAtEpochMs"] = json!(reading.checked_at_epoch_ms);
    result["services"] = json!([]);
    if let Some(name) = reading.account_name {
        result["accountName"] = json!(name);
    }
    match reading.outcome {
        Ok(reading) => result["services"] = reading.services(),
        Err(failure) => result["failure"] = json!(failure.as_str()),
    }
    Ok(result)
}

async fn current_reading(state: &AppState, refresh: bool) -> Reading {
    let asked = Instant::now();
    let mut last = state.outside_tools.lock().await;
    if let Some(reading) = last.as_ref() {
        // One that ended while this caller waited is as new as asked for.
        let new_enough = if refresh {
            reading.finished >= asked
        } else {
            reading.outcome.is_ok() && reading.finished.elapsed() < READING_KEPT
        };
        if new_enough {
            return reading.clone();
        }
    }
    let plan = state.core.lock().await.plan_outside_tool_reading();
    let (account_name, outcome) = match plan {
        Ok(plan) => (
            plan.account_name().map(str::to_owned),
            tokio::task::spawn_blocking(move || plan.execute())
                .await
                .unwrap_or(Err(OutsideToolReadingFailure::Unreadable)),
        ),
        Err(failure) => (None, Err(failure)),
    };
    let reading = Reading {
        account_name,
        outcome,
        checked_at_epoch_ms: termloop_platform::current_epoch_ms(),
        finished: Instant::now(),
    };
    *last = Some(reading.clone());
    reading
}

/// The skills installed for Claude for every folder, from the same catalogue
/// the desktop shows. They are read from disk: starting the agent the way it
/// lists them would also run its person's hooks.
async fn skills(state: &AppState) -> Value {
    let manager = state.skill_manager.clone();
    let line = |text: &str, max: usize| {
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|character| !character.is_control())
            .take(max)
            .collect::<String>()
    };
    tokio::task::spawn_blocking(move || {
        let Ok(catalog) = manager.catalog(termloop_platform::SkillCatalogScope::global()) else {
            return json!([]);
        };
        catalog
            .skills
            .iter()
            .filter(|skill| {
                skill
                    .agents
                    .contains(&termloop_platform::SkillAgent::Claude)
            })
            .map(|skill| (line(&skill.name, SKILL_NAME_MAX_CHARS), &skill.description))
            .filter(|(name, _)| !name.is_empty())
            .take(SKILLS_MAX)
            .map(|(name, description)| {
                json!({
                    "name": name,
                    "description": line(description, SKILL_DESCRIPTION_MAX_CHARS),
                })
            })
            .collect::<Value>()
    })
    .await
    .unwrap_or_else(|_| json!([]))
}
