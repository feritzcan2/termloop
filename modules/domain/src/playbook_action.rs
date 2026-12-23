//! What a Playbook step does once it is answered, beside asking its fixer.
//!
//! A Check answers; an action follows the answer and never changes it or where
//! the Task goes. TermLoop posts a comment itself; an agent does what lies
//! outside TermLoop. The fixer is the one other action and stays the step's own
//! field. Each action of each answer runs at most once per entry of the Task
//! into the step and head commit, which a stored `PlaybookActionRun` proves.

use serde::{Deserialize, Serialize};

use crate::{PlaybookAgentAction, PlaybookStepAnswer};

pub const PLAYBOOK_ACTION_COMMENT_MAX_BYTES: usize = 2 * 1024;
/// Kept per Project, the newest.
pub const PLAYBOOK_ACTION_RUNS_PER_PROJECT_MAX: usize = 500;

/// The only names a comment may use. Neither comes from the pull request or
/// from an agent, so nobody but the admin decides what the server says.
const PLACEHOLDERS: [&str; 2] = ["step", "answer"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum PlaybookStepAction {
    /// Posts `text` on the Task's pull request as the server's GitHub App.
    Comment { text: String },
    /// Starts an agent that does something outside TermLoop.
    Agent(PlaybookAgentAction),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookStepActionKind {
    Comment,
    Agent,
}

/// Why a step's actions cannot be saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybookActionProblem {
    Empty,
    TooLong,
    /// A control character other than a line break or a tab.
    NotPlainText,
    /// `{{` without a known name and `}}` right after it.
    UnknownPlaceholder(String),
    /// More than one action of a kind for one answer.
    Repeated,
    Agent(&'static str),
}

impl std::fmt::Display for PlaybookActionProblem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("the comment is empty"),
            Self::TooLong => write!(
                formatter,
                "the comment is longer than {PLAYBOOK_ACTION_COMMENT_MAX_BYTES} bytes"
            ),
            Self::NotPlainText => formatter.write_str("the comment has control characters"),
            Self::UnknownPlaceholder(name) => write!(
                formatter,
                "the comment uses {name}, but only {{{{step}}}} and {{{{answer}}}} can be filled in"
            ),
            Self::Repeated => {
                formatter.write_str("only one comment and one agent action per answer are possible")
            }
            Self::Agent(problem) => formatter.write_str(problem),
        }
    }
}

/// A piece of a comment: text as it is, or the name of a placeholder. `Err`
/// is what follows a `{{` that starts no known placeholder.
fn pieces(text: &str) -> impl Iterator<Item = Result<(&str, Option<&'static str>), &str>> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let current = rest.take()?;
        let Some(at) = current.find("{{") else {
            return (!current.is_empty()).then_some(Ok((current, None)));
        };
        let after = &current[at + 2..];
        let known = PLACEHOLDERS.into_iter().find(|name| {
            after
                .strip_prefix(name)
                .is_some_and(|tail| tail.starts_with("}}"))
        });
        Some(match known {
            Some(name) => {
                rest = Some(&after[name.len() + 2..]);
                Ok((&current[..at], Some(name)))
            }
            None => Err(&current[at..]),
        })
    })
}

impl PlaybookStepAction {
    pub fn kind(&self) -> PlaybookStepActionKind {
        match self {
            Self::Comment { .. } => PlaybookStepActionKind::Comment,
            Self::Agent(_) => PlaybookStepActionKind::Agent,
        }
    }

    pub fn problem(&self) -> Option<PlaybookActionProblem> {
        let text = match self {
            Self::Comment { text } => text,
            Self::Agent(action) => return action.problem().map(PlaybookActionProblem::Agent),
        };
        if text.trim().is_empty() {
            return Some(PlaybookActionProblem::Empty);
        }
        if text.len() > PLAYBOOK_ACTION_COMMENT_MAX_BYTES {
            return Some(PlaybookActionProblem::TooLong);
        }
        if text
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
        {
            return Some(PlaybookActionProblem::NotPlainText);
        }
        pieces(text).find_map(Result::err).map(|unknown| {
            let end = unknown.find("}}").map_or(unknown.len(), |end| end + 2);
            let mut name = unknown[..end].chars().take(40).collect::<String>();
            name.retain(|character| !character.is_control());
            PlaybookActionProblem::UnknownPlaceholder(name)
        })
    }
}

/// The comment as it is posted. A title that itself reads like a placeholder
/// stays as it is.
pub fn playbook_action_comment(text: &str, step_title: &str, answer: PlaybookStepAnswer) -> String {
    let mut comment = String::with_capacity(text.len() + step_title.len());
    for piece in pieces(text) {
        match piece {
            Ok((plain, placeholder)) => {
                comment.push_str(plain);
                comment.push_str(match (placeholder, answer) {
                    (None, _) => "",
                    (Some("step"), _) => step_title,
                    (Some(_), PlaybookStepAnswer::Yes) => "yes",
                    (Some(_), PlaybookStepAnswer::No) => "no",
                });
            }
            Err(rest) => comment.push_str(rest),
        }
    }
    comment
}

/// The first reason one answer's actions cannot be saved.
pub fn playbook_actions_problem(actions: &[PlaybookStepAction]) -> Option<PlaybookActionProblem> {
    actions.iter().enumerate().find_map(|(index, action)| {
        if actions[..index]
            .iter()
            .any(|earlier| earlier.kind() == action.kind())
        {
            return Some(PlaybookActionProblem::Repeated);
        }
        action.problem()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookActionState {
    /// Not done yet; `reason` says why the last try did not do it.
    Waiting,
    Done,
    /// Not tried again.
    Failed,
    /// Its agent was started, or is about to be. Only an agent action.
    Running,
    /// Its agent started and nobody knows what came of it. It is never
    /// repeated by itself, since it may have done it. Only an agent action.
    Unclear,
}

impl PlaybookActionState {
    pub fn is_over(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Unclear)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookActionReason {
    PublishingOff,
    GithubAppNotInstalled,
    PermissionDenied,
    CredentialsInvalid,
    RateLimited,
    ProviderUnavailable,
    NotFound,
    Rejected,
    MalformedResponse,
    /// The host may or may not have done it, and could not be asked since.
    OutcomeUnknown,
    HeadMoved,
    ActionRemoved,
    PullRequestUnavailable,
    /// An admin no longer allows a tool the agent needs.
    ToolNotAllowed,
    /// The Team agent is gone or cannot run on this server.
    AgentUnavailable,
    /// Only Claude acts outside TermLoop for now.
    ProviderUnsupported,
    /// The agent's process never started, so nothing was done.
    AgentCouldNotStart,
    AgentReportedFailure,
    /// The agent ended without saying what came of it.
    NoReport,
    TimedOut,
    ServerStopped,
}

/// One action of one answer: first the intent, stored with the answer itself,
/// then what became of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookActionRun {
    /// Random. A posted comment carries it, so it can be found again.
    pub id: String,
    pub project_id: String,
    pub task_id: String,
    pub milestone_id: String,
    pub milestone_title: String,
    /// How often exits had brought the Task into the step.
    pub entry: u32,
    pub head_commit: String,
    pub answer: PlaybookStepAnswer,
    pub kind: PlaybookStepActionKind,
    pub created_at_epoch_ms: u64,
    pub state: PlaybookActionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<PlaybookActionReason>,
    /// Calls to the host that counted against the bound.
    #[serde(default)]
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_attempt_at_epoch_ms: Option<u64>,
    /// Set before every call that could post and cleared by its answer: while
    /// it is set the comment may exist, so it is looked for before a new one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unconfirmed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_epoch_ms: Option<u64>,
    /// What an agent action does, as its step named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The sentence its agent reported. Untrusted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl PlaybookActionRun {
    /// Whether both are the same action of the same answer.
    pub fn is_same_action(&self, other: &Self) -> bool {
        (
            &self.task_id,
            &self.milestone_id,
            self.entry,
            &self.head_commit,
            self.answer,
            self.kind,
        ) == (
            &other.task_id,
            &other.milestone_id,
            other.entry,
            &other.head_commit,
            other.answer,
            other.kind,
        )
    }

    /// Whether `next` is this run with another result.
    pub fn may_become(&self, next: &Self) -> bool {
        !self.state.is_over() && self.is_result_of(next)
    }

    /// This run as it waits to be done once more, when a person may ask for
    /// that: an agent action that failed or ended unclear.
    pub fn run_again(&self) -> Option<Self> {
        (self.kind == PlaybookStepActionKind::Agent
            && matches!(
                self.state,
                PlaybookActionState::Failed | PlaybookActionState::Unclear
            ))
        .then(|| Self {
            state: PlaybookActionState::Waiting,
            reason: None,
            attempts: 0,
            last_attempt_at_epoch_ms: None,
            unconfirmed: false,
            finished_at_epoch_ms: None,
            message: None,
            ..self.clone()
        })
    }

    fn is_result_of(&self, next: &Self) -> bool {
        Self {
            state: next.state,
            reason: next.reason,
            attempts: next.attempts,
            last_attempt_at_epoch_ms: next.last_attempt_at_epoch_ms,
            unconfirmed: next.unconfirmed,
            comment_id: next.comment_id,
            finished_at_epoch_ms: next.finished_at_epoch_ms,
            message: next.message.clone(),
            ..self.clone()
        } == *next
    }

    pub fn is_valid(&self) -> bool {
        let text = |value: &str, max: usize| {
            !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
        };
        [
            &self.id,
            &self.project_id,
            &self.task_id,
            &self.milestone_id,
        ]
        .into_iter()
        .all(|id| text(id, 256))
            && text(&self.milestone_title, 1_000)
            && crate::valid_commit_oid(&self.head_commit)
            && self.finished_at_epoch_ms.is_some() == self.state.is_over()
            && self.name.is_some() == (self.kind == PlaybookStepActionKind::Agent)
            && self.name.as_deref().is_none_or(|name| text(name, 320))
            && self
                .message
                .as_deref()
                .is_none_or(|message| text(message, crate::OUTSIDE_ACTION_MESSAGE_MAX_BYTES))
            && match self.kind {
                PlaybookStepActionKind::Comment => {
                    self.message.is_none()
                        && self.comment_id.is_some() == (self.state == PlaybookActionState::Done)
                        && self.comment_id != Some(0)
                }
                PlaybookStepActionKind::Agent => self.comment_id.is_none(),
            }
            && match self.state {
                PlaybookActionState::Waiting => true,
                PlaybookActionState::Done => self.reason.is_none() && !self.unconfirmed,
                PlaybookActionState::Failed => self.reason.is_some(),
                PlaybookActionState::Running => {
                    self.kind == PlaybookStepActionKind::Agent && self.unconfirmed
                }
                PlaybookActionState::Unclear => {
                    self.kind == PlaybookStepActionKind::Agent
                        && self.unconfirmed
                        && self.reason.is_some()
                }
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(kind: PlaybookStepActionKind, state: PlaybookActionState) -> PlaybookActionRun {
        let agent = kind == PlaybookStepActionKind::Agent;
        PlaybookActionRun {
            id: "run".into(),
            project_id: "project".into(),
            task_id: "task".into(),
            milestone_id: "step".into(),
            milestone_title: "Step".into(),
            entry: 0,
            head_commit: "a".repeat(40),
            answer: PlaybookStepAnswer::Yes,
            kind,
            created_at_epoch_ms: 1,
            state,
            reason: (state == PlaybookActionState::Unclear)
                .then_some(PlaybookActionReason::NoReport),
            attempts: 1,
            last_attempt_at_epoch_ms: Some(2),
            unconfirmed: matches!(
                state,
                PlaybookActionState::Running | PlaybookActionState::Unclear
            ),
            comment_id: None,
            finished_at_epoch_ms: state.is_over().then_some(3),
            name: agent.then(|| "Tell the team".into()),
            message: None,
        }
    }

    #[test]
    fn only_an_agent_action_runs_ends_unclear_and_is_done_again() {
        use PlaybookActionState::{Done, Running, Unclear, Waiting};
        let agent = |state| run(PlaybookStepActionKind::Agent, state);
        for state in [Waiting, Running, Unclear, Done] {
            assert!(agent(state).is_valid(), "{state:?}");
        }
        for state in [Running, Unclear, Done] {
            assert!(!run(PlaybookStepActionKind::Comment, state).is_valid());
        }
        assert!(agent(Running).may_become(&agent(Unclear)));
        // Nothing takes an ended run further by itself.
        assert!(!agent(Unclear).may_become(&agent(Running)));
        assert!(!agent(Done).may_become(&agent(Waiting)));
        let again = agent(Unclear).run_again().unwrap();
        assert!(again.is_valid() && again.is_same_action(&agent(Unclear)));
        assert_eq!((again.state, again.attempts), (Waiting, 0));
        assert_eq!(agent(Done).run_again(), None);
        assert_eq!(agent(Running).run_again(), None);
    }

    fn comment(text: &str) -> PlaybookStepAction {
        PlaybookStepAction::Comment { text: text.into() }
    }

    #[test]
    fn a_comment_fills_in_only_the_step_and_the_answer() {
        assert_eq!(
            playbook_action_comment(
                "{{step}}: {{answer}}! @team {x} {{answer}}",
                "Is {{answer}} ok?",
                PlaybookStepAnswer::No
            ),
            "Is {{answer}} ok?: no! @team {x} no"
        );
        assert_eq!(
            playbook_action_comment("Plain", "Step", PlaybookStepAnswer::Yes),
            "Plain"
        );
    }

    #[test]
    fn unknown_placeholders_and_unusable_texts_are_refused() {
        for text in ["Hi @team, **{{step}}**\n\n- {{answer}}\t{ok}", "é"] {
            assert_eq!(comment(text).problem(), None, "{text}");
        }
        for (text, name) in [
            ("By {{author}}.", "{{author}}"),
            ("{{ step }}", "{{ step }}"),
            ("{{evidence", "{{evidence"),
            ("{{step}} {{title}}", "{{title}}"),
            ("{{{step}}}", "{{{step}}"),
        ] {
            assert_eq!(
                comment(text).problem(),
                Some(PlaybookActionProblem::UnknownPlaceholder(name.into())),
                "{text}"
            );
        }
        assert_eq!(comment(" \n").problem(), Some(PlaybookActionProblem::Empty));
        assert_eq!(
            comment("a\u{0}").problem(),
            Some(PlaybookActionProblem::NotPlainText)
        );
        let longest = "é".repeat(PLAYBOOK_ACTION_COMMENT_MAX_BYTES / 2);
        assert_eq!(comment(&longest).problem(), None);
        assert_eq!(
            comment(&format!("{longest}a")).problem(),
            Some(PlaybookActionProblem::TooLong)
        );
        assert_eq!(
            playbook_actions_problem(&[comment("a"), comment("b")]),
            Some(PlaybookActionProblem::Repeated)
        );
    }
}
