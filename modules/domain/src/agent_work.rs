//! Work a person asked a Team agent to do: a title, instructions, and the
//! tracked branch it starts from. The agent's change becomes one commit on a
//! new branch and a pull request of the server's own App. Who may ask, and
//! from where, is decided before a request gets here.

use serde::{Deserialize, Serialize};

use crate::{PlaybookDecisionActor, PlaybookRunCommands};

/// Kept per Project, the newest, besides those that are not over yet.
pub const AGENT_WORK_PER_PROJECT_MAX: usize = 50;
/// Requests of one Project that wait or run. One more is refused.
pub const AGENT_WORK_OPEN_MAX: usize = 20;
/// Requests of one Project that run at once. The others wait their turn.
pub const AGENT_WORK_IN_FLIGHT_MAX: usize = 2;
pub const AGENT_WORK_TITLE_MAX_CHARS: usize = 120;
pub const AGENT_WORK_INSTRUCTIONS_MAX_BYTES: usize = 8 * 1_024;
pub const AGENT_WORK_DETAIL_MAX_BYTES: usize = 1_000;
/// The folder of every branch the server makes for work.
const BRANCH_FOLDER: &str = "termloop";
const BRANCH_ID_CHARS: usize = 8;
const BRANCH_SLUG_MAX_CHARS: usize = 40;

/// Where a request came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentWorkSource {
    Dashboard,
    Cli,
}

impl AgentWorkSource {
    /// As a pull request names it to people.
    pub fn label(self) -> &'static str {
        match self {
            Self::Dashboard => "the TermLoop dashboard",
            Self::Cli => "the TermLoop command line",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentWorkState {
    Queued,
    /// Its checkout and container are being made.
    Preparing,
    Working,
    PushedAndOpened,
    /// The agent ended and submitted no change, which is a valid outcome.
    NothingToSubmit,
    Failed,
    Cancelled,
}

impl AgentWorkState {
    pub fn is_over(self) -> bool {
        !matches!(self, Self::Queued | Self::Preparing | Self::Working)
    }

    fn may_become(self, next: Self) -> bool {
        match self {
            Self::Queued => matches!(next, Self::Preparing | Self::Cancelled),
            // Back to waiting when something it needs is missing.
            Self::Preparing => matches!(
                next,
                Self::Queued | Self::Working | Self::Failed | Self::Cancelled
            ),
            Self::Working => next.is_over(),
            _ => false,
        }
    }
}

/// Why work failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentWorkFailure {
    AgentCouldNotStart,
    TimedOut,
    RunDiskLimit,
    /// Its agent, base branch, or run environment changed while it worked.
    SettingsChanged,
    /// The agent's last submission was not taken, for the reason in `detail`.
    SubmissionRefused,
    /// The new branch's name is taken, or one nothing is pushed to.
    BranchRefused,
    PushRefused,
    /// Nobody can say whether the commit reached GitHub.
    PushUnknown,
    /// The commit is on its branch, but no pull request could be opened.
    PullRequestNotOpened,
    GithubUnavailable,
    ServerRestarted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentWorkRecord {
    pub id: String,
    pub project_id: String,
    /// The caller's own key: asking again with it is the same request.
    pub request_id: String,
    pub source: AgentWorkSource,
    pub requested_by: PlaybookDecisionActor,
    pub base_branch: String,
    /// Both are untrusted text of whoever asked.
    pub title: String,
    pub instructions: String,
    pub team_agent_id: String,
    pub team_agent_name: String,
    pub created_at_epoch_ms: u64,
    pub state: AgentWorkState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_epoch_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_epoch_ms: Option<u64>,
    /// `owner/name` on GitHub, as the Project's remote named it at the start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_commit: Option<String>,
    /// The new branch. It exists on GitHub only once `pushed_commit` is set,
    /// or may when the push had no clear end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request_number: Option<u64>,
    /// The agent's own untrusted words about its change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<AgentWorkFailure>,
    /// More about the end, for a person. It may name untrusted paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<PlaybookRunCommands>,
}

pub fn valid_agent_work_title(title: &str) -> bool {
    !title.is_empty()
        && title.trim() == title
        && title.chars().count() <= AGENT_WORK_TITLE_MAX_CHARS
        && !title.chars().any(char::is_control)
}

pub fn valid_agent_work_instructions(instructions: &str) -> bool {
    !instructions.trim().is_empty()
        && instructions.len() <= AGENT_WORK_INSTRUCTIONS_MAX_BYTES
        && !instructions
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
}

/// The branch a piece of work is pushed to. The server names it; the title
/// only makes it readable.
pub fn agent_work_branch(id: &str, title: &str) -> String {
    let id = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(BRANCH_ID_CHARS)
        .collect::<String>()
        .to_ascii_lowercase();
    let mut slug = String::new();
    for character in title.chars() {
        if slug.len() >= BRANCH_SLUG_MAX_CHARS {
            break;
        }
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    match slug.trim_end_matches('-') {
        "" => format!("{BRANCH_FOLDER}/{id}"),
        slug => format!("{BRANCH_FOLDER}/{id}-{slug}"),
    }
}

impl AgentWorkRecord {
    pub fn is_valid(&self) -> bool {
        let text = |value: &str, max: usize| {
            !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
        };
        let commit = |value: &Option<String>| value.as_deref().is_none_or(crate::valid_commit_oid);
        let started = matches!(self.state, AgentWorkState::Working)
            || self.state == AgentWorkState::PushedAndOpened;
        [&self.id, &self.project_id, &self.request_id]
            .into_iter()
            .all(|id| text(id, 256))
            && self.requested_by.is_valid()
            && crate::valid_tracked_branch_name(&self.base_branch)
            && valid_agent_work_title(&self.title)
            && valid_agent_work_instructions(&self.instructions)
            && crate::valid_team_agent_id(&self.team_agent_id)
            && text(&self.team_agent_name, 400)
            && (!started
                || (self.started_at_epoch_ms.is_some()
                    && self.repository.is_some()
                    && self.base_commit.is_some()
                    && self.branch.is_some()))
            && self.finished_at_epoch_ms.is_some() == self.state.is_over()
            && self
                .repository
                .as_deref()
                .is_none_or(|repository| text(repository, 256))
            && self.branch.as_deref().is_none_or(|branch| {
                crate::valid_tracked_branch_name(branch)
                    && branch.starts_with(&format!("{BRANCH_FOLDER}/"))
            })
            && commit(&self.base_commit)
            && commit(&self.pushed_commit)
            && self.pull_request_number.is_some() == (self.state == AgentWorkState::PushedAndOpened)
            && (self.pull_request_number.is_none() || self.pushed_commit.is_some())
            && self.failure.is_some() == (self.state == AgentWorkState::Failed)
            && self
                .summary
                .as_deref()
                .is_none_or(|summary| text(summary, crate::FIXER_SUMMARY_MAX_BYTES))
            && self
                .detail
                .as_deref()
                .is_none_or(|detail| text(detail, AGENT_WORK_DETAIL_MAX_BYTES))
            && self.commands.is_none_or(|commands| commands.is_valid())
    }

    /// Whether both ask for the same thing.
    pub fn asks_the_same_as(&self, other: &Self) -> bool {
        self.project_id == other.project_id
            && self.source == other.source
            && self.base_branch == other.base_branch
            && self.title == other.title
            && self.instructions == other.instructions
            && self.team_agent_id == other.team_agent_id
    }

    /// Whether `next` is this request one step further: what was asked, by
    /// whom, and when never changes.
    pub fn may_become(&self, next: &Self) -> bool {
        self.state.may_become(next.state)
            && Self {
                state: next.state,
                started_at_epoch_ms: next.started_at_epoch_ms,
                finished_at_epoch_ms: next.finished_at_epoch_ms,
                repository: next.repository.clone(),
                base_commit: next.base_commit.clone(),
                branch: next.branch.clone(),
                pushed_commit: next.pushed_commit.clone(),
                pull_request_number: next.pull_request_number,
                summary: next.summary.clone(),
                failure: next.failure,
                detail: next.detail.clone(),
                commands: next.commands,
                ..self.clone()
            } == *next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_names_a_plain_branch_whatever_the_title_says() {
        for (title, branch) in [
            ("Add a dark mode!", "termloop/0f8a12bc-add-a-dark-mode"),
            ("../../main", "termloop/0f8a12bc-main"),
            ("Şifre — 🔒", "termloop/0f8a12bc-ifre"),
            ("日本", "termloop/0f8a12bc"),
            (
                "a very long title that goes on and on and on",
                "termloop/0f8a12bc-a-very-long-title-that-goes-on-and-on-an",
            ),
        ] {
            assert_eq!(
                agent_work_branch("0F8A12BC-7d1e-4b5f-9f8e-000000000000", title),
                branch
            );
        }
    }

    #[test]
    fn a_state_only_moves_forward_or_back_to_the_queue() {
        use AgentWorkState::*;
        assert!(Queued.may_become(Preparing));
        assert!(Preparing.may_become(Queued));
        assert!(!Queued.may_become(Working));
        assert!(!Working.may_become(Queued));
        for over in [PushedAndOpened, NothingToSubmit, Failed, Cancelled] {
            assert!(Working.may_become(over));
            assert!(!over.may_become(Queued) && !over.may_become(Failed));
        }
    }

    #[test]
    fn instructions_are_bounded_plain_text() {
        assert!(valid_agent_work_instructions("Do it.\n\t- twice"));
        assert!(!valid_agent_work_instructions(" \n"));
        assert!(!valid_agent_work_instructions("a\u{1b}[2J"));
        assert!(valid_agent_work_instructions(
            &"a".repeat(AGENT_WORK_INSTRUCTIONS_MAX_BYTES)
        ));
        assert!(!valid_agent_work_instructions(
            &"a".repeat(AGENT_WORK_INSTRUCTIONS_MAX_BYTES + 1)
        ));
        assert!(!valid_agent_work_title("two\nlines"));
    }
}
