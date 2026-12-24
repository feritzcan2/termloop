//! A step nobody could answer: its agent did not start, stopped without a
//! report, or lacks a tool or service. That is no answer to the step's
//! question, so nothing follows from it: no exit, no action, no fixer. It is
//! told as a technical error, asked again on the step's own cadence, and at
//! once when an admin says so.
//!
//! Only a change nobody watches is told this way: one imported from a pull
//! request in a Project without a Steward.

use serde_json::{Value, json};
use termloop_domain::{
    PLAYBOOK_TECHNICAL_ERROR_NEEDS_MAX_BYTES, PlaybookStepProgress, PlaybookStepVerdict,
    PlaybookTechnicalError, PlaybookWaitingOn, PlaybookWaitingOnKind,
};

use super::{StepAnswerKind, StewardStepVerdict};
use crate::companion_integrations::tracker_runtime::TrackerCheckCapability;
use crate::outside_services::OUTSIDE_SERVICE_NOT_CONNECTED;
use crate::team_agents::{OUTSIDE_TOOL_NOT_ALLOWED, TEAM_AGENT_MISSING, TEAM_AGENT_UNAVAILABLE};
use crate::{CoreError, CoreRuntime};

/// What a step says for a typed reason its agent could not start or go on
/// for, with what was missing. `None` for a reason that passes by itself,
/// such as no free place. It may be published on a pull request, so it names
/// no path or account.
fn told(reason: &str, needs: Option<&str>) -> Option<String> {
    let named = |what: &str, otherwise: &str| {
        needs.map_or_else(|| otherwise.to_owned(), |name| format!("{what} {name}"))
    };
    let problem = match reason {
        OUTSIDE_SERVICE_NOT_CONNECTED => format!(
            "{} is not connected to the server's agent account, or has more tools than one run can get",
            named("the service", "a service its agent needs")
        ),
        OUTSIDE_TOOL_NOT_ALLOWED => format!(
            "{} is not allowed on this server",
            named(
                "the outside tool or service",
                "an outside tool of its agent"
            )
        ),
        TEAM_AGENT_MISSING => "the agent the step names is not on this server".into(),
        TEAM_AGENT_UNAVAILABLE => "the agent the step names cannot run on this server".into(),
        "noEvaluatorAgent" => "no agent on this server can check it".into(),
        "evaluatorUnavailable" => "the agent that checks it could not start".into(),
        "containerRuntimeUnavailable" => "the server cannot run containers now".into(),
        "runEnvironmentMissing" => {
            "its agent runs commands, and the Project has no run environment turned on".into()
        }
        "runImageMissing" => "the run environment's image is not on the server".into(),
        "runContainerFailed" => {
            "the container for the agent's commands could not be started".into()
        }
        "runDiskLimit" => "the run used more disk than the run environment allows".into(),
        "runCacheMissing" => "the Project's dependency cache has to be warmed again".into(),
        "runNetworkUnavailable" | "runProxyImageMissing" | "runProxyFailed" => {
            "the network of the run environment could not be set up".into()
        }
        _ => return None,
    };
    Some(format!(
        "Nobody checked this step: {problem}. TermLoop tries again by itself, and an admin can ask again once it is fixed."
    ))
}

impl CoreRuntime {
    fn tells_technical_errors(&self, project_id: &str, task_id: &str) -> bool {
        self.task_is_pull_request_import(task_id)
            && !self
                .store
                .steward_configurations()
                .iter()
                .any(|configuration| configuration.project_id == project_id)
    }

    pub(crate) fn step_has_technical_error(&self, task_id: &str, milestone_id: &str) -> bool {
        self.store.playbook_step_progress().iter().any(|answer| {
            answer.task_id == task_id
                && answer.milestone_id == milestone_id
                && answer.technical_error.is_some()
        })
    }

    /// The technical error to keep with an answer about to be stored.
    /// `previous` is the row it replaces: one problem has one beginning.
    pub(super) fn technical_error_of(
        &self,
        project_id: &str,
        verdict: &StewardStepVerdict,
        kind: &StepAnswerKind,
        previous: Option<&PlaybookStepProgress>,
        now: u64,
    ) -> Option<PlaybookTechnicalError> {
        let needs = match kind {
            StepAnswerKind::TechnicalError { needs } => needs.clone(),
            // The agent answered that it could not reach what it needs.
            StepAnswerKind::Given => verdict
                .waiting_on
                .as_ref()
                .filter(|waiting_on| {
                    verdict.verdict == PlaybookStepVerdict::Blocked
                        && waiting_on.kind == PlaybookWaitingOnKind::Connector
                })?
                .reference
                .clone(),
            StepAnswerKind::Unanswered => return None,
        };
        self.tells_technical_errors(project_id, &verdict.task_id)
            .then(|| PlaybookTechnicalError {
                needs: needs
                    .as_deref()
                    .map(|needs| {
                        crate::runtime::playbook_fixer::submission::one_line(
                            needs,
                            PLAYBOOK_TECHNICAL_ERROR_NEEDS_MAX_BYTES,
                        )
                    })
                    .filter(|needs| !needs.is_empty()),
                since_epoch_ms: previous
                    .and_then(|answer| answer.technical_error.as_ref())
                    .map_or(now, |error| error.since_epoch_ms),
            })
    }

    /// Records that nobody could check the step, through the path a reported
    /// verdict takes.
    pub(crate) fn record_technical_error(
        &mut self,
        capability: &TrackerCheckCapability,
        task_id: &str,
        verdict: PlaybookStepVerdict,
        evidence: String,
        needs: Option<String>,
        now: u64,
    ) -> Result<Value, CoreError> {
        self.record_step_verdicts(
            capability,
            vec![StewardStepVerdict {
                task_id: task_id.to_owned(),
                verdict,
                evidence,
                due_in_seconds: None,
                waiting_on: Some(PlaybookWaitingOn {
                    kind: PlaybookWaitingOnKind::Other,
                    reference: None,
                    watch_id: None,
                }),
            }],
            termloop_platform::generate_opaque_id(),
            now,
            StepAnswerKind::TechnicalError { needs },
        )
    }

    /// Tells a step that could not start for `reason` as a technical error.
    /// `false`, changing nothing, when it is not one to tell.
    pub(crate) fn tell_deferred_step(
        &mut self,
        capability: &TrackerCheckCapability,
        task_id: &str,
        assignment: &Value,
        reason: &str,
        now: u64,
    ) -> bool {
        let project_id = &capability.project_id;
        if !self.tells_technical_errors(project_id, task_id) {
            return false;
        }
        let needs = matches!(
            reason,
            OUTSIDE_TOOL_NOT_ALLOWED | OUTSIDE_SERVICE_NOT_CONNECTED
        )
        .then(|| self.assigned_team_agent_id(project_id, assignment))
        .flatten()
        .and_then(|id| self.team_agent(Some(id)))
        .and_then(|agent| self.missing_outside_access(&agent));
        let Some(evidence) = told(reason, needs.as_deref()) else {
            return false;
        };
        self.record_technical_error(
            capability,
            task_id,
            PlaybookStepVerdict::Waiting,
            evidence,
            needs,
            now,
        )
        .is_ok()
    }
}

pub(super) fn project(entry: &PlaybookStepProgress, row: &mut Value) {
    if let Some(error) = &entry.technical_error {
        row["technicalError"] = json!({
            "message": entry.evidence,
            "sinceEpochMs": error.since_epoch_ms,
        });
        if let Some(needs) = &error.needs {
            row["technicalError"]["needs"] = json!(needs);
        }
    }
}

#[cfg(test)]
mod tests;
