//! Work a person or a workflow asked a Team agent to do: a title,
//! instructions, and the tracked branch it starts from. The agent's change
//! becomes one commit on a new branch and a pull request of the server's own
//! App. Who may ask, and from where, is decided before a request gets here.

use serde::{Deserialize, Serialize};

use crate::{AgentWorkRequest, PlaybookDecisionActor, PlaybookRunCommands, PlaybookStepAnswer};

/// Kept per Project, the newest, besides those that are not over yet.
pub const AGENT_WORK_PER_PROJECT_MAX: usize = 50;
/// Requests of one Project that wait or run. One more is refused.
pub const AGENT_WORK_OPEN_MAX: usize = 20;
/// Requests of one Project that run at once. The others wait their turn.
pub const AGENT_WORK_IN_FLIGHT_MAX: usize = 4;
pub const AGENT_WORK_TITLE_MAX_CHARS: usize = 120;
pub const AGENT_WORK_INSTRUCTIONS_MAX_BYTES: usize = 8 * 1_024;
pub const AGENT_WORK_DETAIL_MAX_BYTES: usize = 1_000;
/// The folder of every branch the server makes for work.
const BRANCH_FOLDER: &str = "termloop";
/// What follows the folder for a branch no person asked for.
const WORKFLOW_BRANCH: &str = "workflow-";
/// The same for what an agent action pushed itself. No id is written like it.
const AGENT_ACTION_BRANCH: &str = "workflow-action-";
const BRANCH_ID_CHARS: usize = 8;
const BRANCH_SLUG_MAX_CHARS: usize = 40;

/// Where a request came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentWorkSource {
    Dashboard,
    Cli,
    /// A step of the Project's workflow was answered.
    Workflow,
    /// A person approved the definition of a request.
    Request,
}

impl AgentWorkSource {
    /// As a pull request names it to people.
    pub fn label(self) -> &'static str {
        match self {
            Self::Dashboard => "the TermLoop dashboard",
            Self::Cli => "the TermLoop command line",
            Self::Workflow => "this Project's TermLoop workflow",
            Self::Request => "a request from the team's chat",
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

/// What asked for work of a workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentWorkOrigin {
    /// The stored `PlaybookActionRun`.
    pub action_run_id: String,
    pub milestone_title: String,
    pub answer: PlaybookStepAnswer,
    /// The pull request whose change was answered about.
    pub pull_request_number: u64,
    /// The commit that change landed as, or its head before that.
    pub commit: String,
    /// What the step's judge wrote. Untrusted.
    pub evidence: String,
    /// The agent finds the cause first, and writes nothing when it is not the
    /// change.
    pub finds_cause: bool,
}

pub const AGENT_WORK_EVIDENCE_MAX_BYTES: usize = 2 * 1_024;

impl AgentWorkOrigin {
    fn is_valid(&self) -> bool {
        !self.action_run_id.trim().is_empty()
            && self.action_run_id.len() <= 256
            && !self.milestone_title.trim().is_empty()
            && self.milestone_title.len() <= 1_000
            && self.pull_request_number > 0
            && crate::valid_commit_oid(&self.commit)
            && self.evidence.len() <= AGENT_WORK_EVIDENCE_MAX_BYTES
    }
}

/// Why an agent that looked for a cause wrote nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentWorkFinding {
    /// The server, permissions, a flaky check, or somebody else's change.
    NotCausedByChange,
    Unsure,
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
    /// Present exactly for the source workflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<AgentWorkOrigin>,
    /// Present exactly for the source request: what a person approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<AgentWorkRequest>,
    /// Only with nothingToSubmit; `detail` has the agent's reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding: Option<AgentWorkFinding>,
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
pub fn agent_work_branch(id: &str, title: &str, source: AgentWorkSource) -> String {
    let kind = match source {
        AgentWorkSource::Workflow => WORKFLOW_BRANCH,
        AgentWorkSource::Dashboard | AgentWorkSource::Cli | AgentWorkSource::Request => "",
    };
    named_branch(kind, id, title)
}

/// The branch an agent action that works with the repository pushes. It is
/// a workflow's branch of its own kind, so it can be told apart later.
pub fn agent_action_branch(id: &str, title: &str) -> String {
    named_branch(AGENT_ACTION_BRANCH, id, title)
}

pub fn is_agent_action_branch(branch: &str) -> bool {
    branch
        .strip_prefix(BRANCH_FOLDER)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| rest.starts_with(AGENT_ACTION_BRANCH))
}

fn named_branch(kind: &str, id: &str, title: &str) -> String {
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
        "" => format!("{BRANCH_FOLDER}/{kind}{id}"),
        slug => format!("{BRANCH_FOLDER}/{kind}{id}-{slug}"),
    }
}

/// Whether a workflow's own work is pushed to branches of this name. It lasts
/// longer than any record, and holds for every Project and server of the
/// repository. A person who picks such a name only gets less done for it.
pub fn is_workflow_branch(branch: &str) -> bool {
    branch
        .strip_prefix(BRANCH_FOLDER)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| rest.starts_with(WORKFLOW_BRANCH))
}

/// Whether a person's address stands in `word`. What package managers write
/// looks the same but for its end: `left-pad@1.3.0`.
fn holds_an_address(word: &str) -> bool {
    let ends_name =
        |character: char| !(character.is_ascii_alphanumeric() || ".-".contains(character));
    word.match_indices('@').any(|(at, _)| {
        let host = &word[at + 1..];
        // An address in another alphabet is one, too.
        let host = match host.find(ends_name) {
            Some(end) if host[end..].starts_with(|next: char| !next.is_ascii()) => host,
            Some(end) => &host[..end],
            None => host,
        };
        let is_named = !word[..at].is_empty() && !word[..at].ends_with('/');
        is_named
            && host.split('.').filter(|part| !part.is_empty()).count() > 1
            && !is_release_number(host)
    })
}

/// `1.2`, `v1.2.3`, or `1.2.3-beta.4`. Four numbers are a computer's address.
fn is_release_number(text: &str) -> bool {
    let text = text.strip_prefix('v').unwrap_or(text);
    let (numbers, named) = text.split_once('-').unwrap_or((text, ""));
    let is_number = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let mut stage = named.split('.');
    (2..=3).contains(&numbers.split('.').count())
        && numbers.split('.').all(is_number)
        && stage.next().is_some()
        && stage.all(is_number)
}

/// Whether `text` seems to hold a credential or an address of a person, so it
/// must not become public. It knows usual forms only.
pub fn may_not_be_public(text: &str) -> bool {
    const STARTS: [&str; 13] = [
        "ghp_",
        "gho_",
        "ghs_",
        "ghu_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "xox",
        "sk-",
        "AKIA",
        "ASIA",
        "eyJ",
        "AIza",
    ];
    text.contains("-----BEGIN")
        || text
            .split(|character: char| {
                character.is_whitespace() || "\"'`=:;,()[]{}<>|".contains(character)
            })
            .any(|word| {
                holds_an_address(word)
                    || (word.len() >= 16 && STARTS.iter().any(|start| word.starts_with(start)))
            })
        || text.contains("://")
            && text.split("://").skip(1).any(|rest| {
                rest.split(['/', '?', ' '])
                    .next()
                    .is_some_and(|host| host.contains('@'))
            })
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
            && self.origin.is_some() == (self.source == AgentWorkSource::Workflow)
            && self.origin.as_ref().is_none_or(AgentWorkOrigin::is_valid)
            && self.request.is_some() == (self.source == AgentWorkSource::Request)
            && self.request.as_ref().is_none_or(AgentWorkRequest::is_valid)
            && (self.finding.is_none()
                || (self.state == AgentWorkState::NothingToSubmit
                    && self.detail.is_some()
                    && self
                        .origin
                        .as_ref()
                        .is_some_and(|origin| origin.finds_cause)))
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
                finding: next.finding,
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
                agent_work_branch(
                    "0F8A12BC-7d1e-4b5f-9f8e-000000000000",
                    title,
                    AgentWorkSource::Cli
                ),
                branch
            );
            assert!(!is_workflow_branch(branch));
        }
        let own = agent_work_branch("0f8a12bc", "Fix it", AgentWorkSource::Workflow);
        assert_eq!(own, "termloop/workflow-0f8a12bc-fix-it");
        assert!(is_workflow_branch(&own));
        assert!(!is_workflow_branch("feature/termloop/workflow-1"));
        assert!(!is_agent_action_branch(&own));
        let picked = agent_action_branch("0f8a12bc-77", "Pick #7 to main");
        assert_eq!(picked, "termloop/workflow-action-0f8a12bc-pick-7-to-main");
        assert!(is_workflow_branch(&picked) && is_agent_action_branch(&picked));
    }

    #[test]
    fn credentials_and_addresses_are_not_for_the_public() {
        for text in [
            "Use ghp_0123456789abcdef0123",
            "token=github_pat_0123456789abcdef",
            "clone https://me:secret@example.com/x",
            "-----BEGIN PRIVATE KEY-----",
            "asked by dana@example.com",
            "mailto:dana@mail.example.com/x",
            "dana@example.com_old",
            "root@10.0.0.12",
            "dana@1.2.3-mail.example.com",
            "dana@1.example.com",
            "/src/left-pad@1.3.0_dana@example.com",
            "dana@bücher.example",
        ] {
            assert!(may_not_be_public(text), "{text}");
        }
        for text in [
            "Read the limit from the settings instead of 10",
            "Update @acme/widgets to 2.1",
            "Skip sk- prefixed ids",
            "npm error left-pad@1.3.0 failed",
            "@acme/widgets@2.0.0-beta.4 needs actions/checkout@v4.1.2",
            "node_modules/.pnpm/vue@3.5.1_typescript@5.9.2/node_modules/vue",
            "left-pad@^1.3.0 and left-pad@npm:1.3.0",
        ] {
            assert!(!may_not_be_public(text), "{text}");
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
