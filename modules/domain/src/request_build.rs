//! What becomes of a request once its definition is approved: nothing, or a
//! Team agent writes the change and TermLoop opens its pull request. Which of
//! the two is fixed on a request when it is made.

use serde::{Deserialize, Serialize};

use crate::request::one_line;
use crate::{
    AGENT_WORK_TITLE_MAX_CHARS, AgentWorkFailure, AgentWorkState, REQUEST_CRITERIA_MAX,
    REQUEST_LINE_MAX_BYTES, REQUEST_SECTION_MAX_BYTES, REQUEST_TITLE_MAX_CHARS, RequestDefinition,
    valid_request_text, valid_team_agent_id, valid_tracked_branch_name,
};

/// Who builds the requests of a Project, and from where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestFlowBuild {
    pub team_agent_id: String,
    pub base_branch: String,
}

/// What happens to new requests of a Project. A Project without one builds
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestFlow {
    pub project_id: String,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<RequestFlowBuild>,
}

impl RequestFlow {
    pub fn is_valid(&self) -> bool {
        one_line(&self.project_id, 256)
            && self.build.as_ref().is_none_or(|build| {
                valid_team_agent_id(&build.team_agent_id)
                    && valid_tracked_branch_name(&build.base_branch)
            })
    }
}

/// The newest work for a request, kept here because its own record makes room
/// for others once it is over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestBuildWork {
    pub id: String,
    pub state: AgentWorkState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<AgentWorkFailure>,
    /// `owner/name` on GitHub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request_number: Option<u64>,
}

impl RequestBuildWork {
    pub fn pull_request_url(&self) -> Option<String> {
        Some(format!(
            "https://github.com/{}/pull/{}",
            self.repository.as_ref()?,
            self.pull_request_number?
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestBuild {
    pub team_agent_id: String,
    /// As it was called when the request was made.
    pub team_agent_name: String,
    pub base_branch: String,
    /// How many pieces of work were started: one for the approval, and one
    /// for every time an admin tried again.
    #[serde(default)]
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<RequestBuildWork>,
    /// Why this attempt waited, as far as the thread was told.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub told_waits: Vec<String>,
}

/// More reasons than there are.
const TOLD_WAITS_MAX: usize = 40;

impl RequestBuild {
    pub fn new(flow: RequestFlowBuild, team_agent_name: String) -> Self {
        Self {
            team_agent_id: flow.team_agent_id,
            team_agent_name,
            base_branch: flow.base_branch,
            attempts: 0,
            work: None,
            told_waits: Vec::new(),
        }
    }

    /// Whether nothing more happens by itself once the request is approved.
    pub fn is_over(&self) -> bool {
        self.work.as_ref().is_some_and(|work| work.state.is_over())
    }

    pub fn may_be_tried_again(&self) -> bool {
        self.work.as_ref().is_some_and(|work| {
            matches!(
                work.state,
                AgentWorkState::Failed | AgentWorkState::Cancelled
            )
        })
    }

    pub(crate) fn is_valid(&self) -> bool {
        valid_team_agent_id(&self.team_agent_id)
            && one_line(&self.team_agent_name, 400)
            && valid_tracked_branch_name(&self.base_branch)
            && self.told_waits.len() <= TOLD_WAITS_MAX
            && self.told_waits.iter().all(|reason| one_line(reason, 128))
            && self.work.as_ref().is_none_or(|work| {
                self.attempts > 0
                    && one_line(&work.id, 256)
                    && work
                        .repository
                        .as_deref()
                        .is_none_or(|name| one_line(name, 256))
                    && work.failure.is_some() == (work.state == AgentWorkState::Failed)
                    && work.pull_request_number.is_some()
                        == (work.state == AgentWorkState::PushedAndOpened)
            })
    }
}

/// What the thread is told of a build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "news", rename_all = "camelCase")]
pub enum RequestBuildNews {
    Started,
    /// For a reason of the queue of work.
    Waits {
        reason: String,
    },
    Opened {
        number: u64,
        url: String,
    },
    NothingToChange,
    Failed {
        failure: AgentWorkFailure,
    },
    Cancelled,
}

/// The approved definition as the agent that builds it gets it, without who
/// said what. Text of people and of an agent, so untrusted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentWorkRequest {
    /// The stored `RequestRecord`.
    pub request_id: String,
    pub title: String,
    pub goal: String,
    pub acceptance_criteria: Vec<String>,
    pub out_of_scope: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl AgentWorkRequest {
    pub fn new(request_id: String, definition: &RequestDefinition) -> Self {
        Self {
            request_id,
            title: definition.title.clone(),
            goal: definition.goal.clone(),
            acceptance_criteria: definition.acceptance_criteria.clone(),
            out_of_scope: definition.out_of_scope.clone(),
            notes: definition.notes.clone(),
        }
    }

    /// Its title as work has one, which is shorter.
    pub fn work_title(&self) -> String {
        let title = self.title.trim();
        if title.chars().count() <= AGENT_WORK_TITLE_MAX_CHARS {
            return title.to_owned();
        }
        let cut = title
            .chars()
            .take(AGENT_WORK_TITLE_MAX_CHARS - 1)
            .collect::<String>();
        format!("{}…", cut.trim_end())
    }

    pub fn is_valid(&self) -> bool {
        let lines = |lines: &[String]| {
            lines.len() <= REQUEST_CRITERIA_MAX
                && lines
                    .iter()
                    .all(|line| one_line(line, REQUEST_LINE_MAX_BYTES))
        };
        one_line(&self.request_id, 256)
            && one_line(&self.title, REQUEST_TITLE_MAX_CHARS * 4)
            && valid_request_text(&self.goal, REQUEST_SECTION_MAX_BYTES)
            && !self.acceptance_criteria.is_empty()
            && lines(&self.acceptance_criteria)
            && lines(&self.out_of_scope)
            && self
                .notes
                .as_deref()
                .is_none_or(|notes| valid_request_text(notes, REQUEST_SECTION_MAX_BYTES))
    }
}
