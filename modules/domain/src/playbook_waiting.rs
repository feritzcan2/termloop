//! What an unpassed Playbook step waits for, how TermLoop watches it without
//! an evaluator, and what a step asks the Task Agent to do on arrival.
//!
//! An evaluator names the one thing a waiting step depends on once. TermLoop
//! then reads that thing itself with a bounded read-only command and asks the
//! evaluator again only when the read changes, so a step waiting hours for a
//! release approval costs one evaluation, not one per retry.

/// The longest reference an evaluator may name: a run ID, pull request
/// number, issue key, connector name, or a project watch's argument.
pub const PLAYBOOK_WAITING_ON_REFERENCE_MAX_BYTES: usize = 200;
/// Watches a Project keeps beside the built-in kinds.
pub const PLAYBOOK_WATCHES_MAX: usize = 16;
pub const PLAYBOOK_WATCH_ID_MAX_BYTES: usize = 64;
pub const PLAYBOOK_WATCH_TITLE_MAX_BYTES: usize = 120;
pub const PLAYBOOK_WATCH_COMMAND_MAX_BYTES: usize = 500;
/// Arguments of one watch command, the executable included.
pub const PLAYBOOK_WATCH_ARGUMENTS_MAX: usize = 24;
/// The placeholder a watch command template replaces with the reference.
pub const PLAYBOOK_WATCH_REFERENCE_PLACEHOLDER: &str = "{ref}";
pub const PLAYBOOK_ON_ENTER_INSTRUCTION_MAX_BYTES: usize = 2_000;
pub const PLAYBOOK_ON_ENTER_DELAY_MAX_SECONDS: u64 = 7 * 86_400;

/// The kind of thing an unpassed step waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookWaitingOnKind {
    /// A GitHub Actions workflow run, named by its run ID.
    GithubRun,
    /// A pull request, named by its number.
    PullRequest,
    /// An issue tracker ticket, named by its key.
    JiraIssue,
    /// Work the Task's own Agent has to do and report.
    AgentWork,
    /// A connector or tool the evaluator needs is unavailable, so the step
    /// cannot be evaluated until someone restores it.
    Connector,
    /// One of the Project's own watches, named by `watch_id`.
    Watch,
    /// Anything TermLoop cannot read itself.
    Other,
}

/// The one thing an unpassed step waits for, as its evaluator named it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookWaitingOn {
    pub kind: PlaybookWaitingOnKind,
    /// The run ID, pull request number, issue key, connector name, or watch
    /// argument. Absent only for `AgentWork` and `Other`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// The Project watch a `Watch` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_id: Option<String>,
}

impl PlaybookWaitingOn {
    pub fn is_valid(&self) -> bool {
        let reference_ok = self.reference.as_deref().is_none_or(valid_reference);
        let reference_required = matches!(
            self.kind,
            PlaybookWaitingOnKind::GithubRun
                | PlaybookWaitingOnKind::PullRequest
                | PlaybookWaitingOnKind::JiraIssue
                | PlaybookWaitingOnKind::Connector
                | PlaybookWaitingOnKind::Watch
        );
        let watch_ok = match (self.kind, &self.watch_id) {
            (PlaybookWaitingOnKind::Watch, Some(id)) => valid_watch_id(id),
            (PlaybookWaitingOnKind::Watch, None) => false,
            (_, watch_id) => watch_id.is_none(),
        };
        reference_ok && (!reference_required || self.reference.is_some()) && watch_ok
    }

    /// The identity of what is waited for, independent of how an evaluator
    /// worded its evidence. Two checks naming the same identity describe the
    /// same wait.
    pub fn identity(&self) -> String {
        format!(
            "{}:{}:{}",
            self.kind.label(),
            self.watch_id.as_deref().unwrap_or(""),
            self.reference.as_deref().unwrap_or("")
        )
    }

    /// The read-only command TermLoop runs to watch this wait itself, with
    /// the reference substituted. `None` when the kind is not watchable or the
    /// watch it names is not in `watches`.
    pub fn watch_arguments(&self, watches: &[PlaybookWatch]) -> Option<Vec<String>> {
        let reference = self.reference.as_deref()?;
        let template = match self.kind {
            PlaybookWaitingOnKind::Watch => {
                let id = self.watch_id.as_deref()?;
                watches
                    .iter()
                    .find(|watch| watch.id == id)
                    .map(|watch| watch.command.as_str())?
            }
            kind => builtin_watch_command(kind)?,
        };
        watch_command_arguments(template, reference)
    }
}

impl PlaybookWaitingOnKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::GithubRun => "githubRun",
            Self::PullRequest => "pullRequest",
            Self::JiraIssue => "jiraIssue",
            Self::AgentWork => "agentWork",
            Self::Connector => "connector",
            Self::Watch => "watch",
            Self::Other => "other",
        }
    }
}

/// The command a built-in kind is watched with. Each prints only the fields
/// that decide the step, so an unchanged state reads identically.
pub fn builtin_watch_command(kind: PlaybookWaitingOnKind) -> Option<&'static str> {
    match kind {
        PlaybookWaitingOnKind::GithubRun => Some("gh run view {ref} --json status,conclusion"),
        PlaybookWaitingOnKind::PullRequest => {
            Some("gh pr view {ref} --json state,isDraft,reviewDecision,mergedAt")
        }
        PlaybookWaitingOnKind::JiraIssue => {
            Some("acli jira workitem view {ref} --fields status --json")
        }
        _ => None,
    }
}

/// A Project's own read-only watch: a command template TermLoop runs to see
/// whether something a step waits for changed. The Playbook builder writes
/// these; a user only approves them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookWatch {
    pub id: String,
    pub title: String,
    /// Whitespace-separated arguments, the first an executable name on
    /// `PATH`. `{ref}` is replaced by the waited-for reference. No shell runs
    /// it, so pipes and redirections are plain arguments.
    pub command: String,
}

impl PlaybookWatch {
    pub fn is_valid(&self) -> bool {
        valid_watch_id(&self.id)
            && !self.title.trim().is_empty()
            && self.title.len() <= PLAYBOOK_WATCH_TITLE_MAX_BYTES
            && !self.title.chars().any(char::is_control)
            && self.command.len() <= PLAYBOOK_WATCH_COMMAND_MAX_BYTES
            && watch_command_arguments(&self.command, "x").is_some()
    }
}

/// Every watch is well formed, bounded, and uniquely named.
pub fn playbook_watches_are_valid(watches: &[PlaybookWatch]) -> bool {
    watches.len() <= PLAYBOOK_WATCHES_MAX
        && watches.iter().all(PlaybookWatch::is_valid)
        && watches
            .iter()
            .enumerate()
            .all(|(index, watch)| !watches[..index].iter().any(|other| other.id == watch.id))
}

/// The arguments of `template` with `{ref}` replaced by `reference`. The
/// reference must be one plain token, so it can never add an argument or
/// reach a shell.
pub fn watch_command_arguments(template: &str, reference: &str) -> Option<Vec<String>> {
    if !valid_reference(reference)
        || reference.chars().any(char::is_whitespace)
        || template.chars().any(char::is_control)
    {
        return None;
    }
    let arguments = template
        .split_whitespace()
        .map(|argument| argument.replace(PLAYBOOK_WATCH_REFERENCE_PLACEHOLDER, reference))
        .collect::<Vec<_>>();
    let executable = arguments.first()?;
    let executable_ok = !executable.is_empty()
        && executable.len() <= 64
        && executable
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    (executable_ok
        && !INTERPRETERS.contains(&executable.to_ascii_lowercase().as_str())
        && arguments.len() <= PLAYBOOK_WATCH_ARGUMENTS_MAX)
        .then_some(arguments)
}

/// Programs that would run their arguments as code. A watch reads one fact;
/// it never hands a template to an interpreter.
const INTERPRETERS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "fish",
    "dash",
    "ksh",
    "csh",
    "tcsh",
    "cmd",
    "powershell",
    "pwsh",
    "python",
    "python3",
    "node",
    "deno",
    "bun",
    "ruby",
    "perl",
    "php",
    "osascript",
    "env",
    "xargs",
    "eval",
    "sudo",
    "doas",
];

fn valid_watch_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= PLAYBOOK_WATCH_ID_MAX_BYTES
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

fn valid_reference(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= PLAYBOOK_WAITING_ON_REFERENCE_MAX_BYTES
        && !value.chars().any(char::is_control)
        && !value.starts_with('-')
}

/// What a step asks the Task's own Agent to do once the Task has stood at it
/// for `delay_seconds`, such as a production investigation one hour after a
/// deploy. TermLoop sends it once per arrival; the step's evaluator still
/// decides whether the work satisfies the step.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookStepOnEnter {
    pub delay_seconds: u64,
    pub instruction: String,
}

impl PlaybookStepOnEnter {
    pub fn is_valid(&self) -> bool {
        self.delay_seconds <= PLAYBOOK_ON_ENTER_DELAY_MAX_SECONDS
            && !self.instruction.trim().is_empty()
            && self.instruction.len() <= PLAYBOOK_ON_ENTER_INSTRUCTION_MAX_BYTES
            && !self
                .instruction
                .chars()
                .any(|character| character.is_control() && character != '\n')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting(kind: PlaybookWaitingOnKind, reference: Option<&str>) -> PlaybookWaitingOn {
        PlaybookWaitingOn {
            kind,
            reference: reference.map(str::to_owned),
            watch_id: None,
        }
    }

    #[test]
    fn readable_kinds_require_a_reference_and_identity_ignores_wording() {
        assert!(!waiting(PlaybookWaitingOnKind::GithubRun, None).is_valid());
        assert!(waiting(PlaybookWaitingOnKind::GithubRun, Some("47039717016")).is_valid());
        assert!(waiting(PlaybookWaitingOnKind::AgentWork, None).is_valid());
        assert!(waiting(PlaybookWaitingOnKind::Connector, Some("slack")).is_valid());
        assert!(!waiting(PlaybookWaitingOnKind::Other, Some("-rf")).is_valid());
        assert_eq!(
            waiting(PlaybookWaitingOnKind::GithubRun, Some("1")).identity(),
            waiting(PlaybookWaitingOnKind::GithubRun, Some("1")).identity()
        );
        assert_ne!(
            waiting(PlaybookWaitingOnKind::GithubRun, Some("1")).identity(),
            waiting(PlaybookWaitingOnKind::GithubRun, Some("2")).identity()
        );
    }

    #[test]
    fn watch_kind_names_a_project_watch() {
        let mut on = waiting(PlaybookWaitingOnKind::Watch, Some("app-1"));
        assert!(!on.is_valid());
        on.watch_id = Some("azure-slot".into());
        assert!(on.is_valid());
        let watches = vec![PlaybookWatch {
            id: "azure-slot".into(),
            title: "Azure slot state".into(),
            command: "az webapp show -n {ref} --query state".into(),
        }];
        assert_eq!(
            on.watch_arguments(&watches).unwrap(),
            ["az", "webapp", "show", "-n", "app-1", "--query", "state"]
        );
        assert!(on.watch_arguments(&[]).is_none());
    }

    #[test]
    fn builtin_kinds_watch_with_fixed_commands_and_others_do_not() {
        let run = waiting(PlaybookWaitingOnKind::GithubRun, Some("42"));
        assert_eq!(
            run.watch_arguments(&[]).unwrap()[..4],
            ["gh", "run", "view", "42"]
        );
        assert!(
            waiting(PlaybookWaitingOnKind::Connector, Some("slack"))
                .watch_arguments(&[])
                .is_none()
        );
        assert!(
            waiting(PlaybookWaitingOnKind::AgentWork, None)
                .watch_arguments(&[])
                .is_none()
        );
    }

    #[test]
    fn a_reference_cannot_add_arguments_or_name_another_program() {
        assert!(watch_command_arguments("gh run view {ref}", "1 --web").is_none());
        assert!(watch_command_arguments("gh run view {ref}", "--web").is_none());
        assert!(watch_command_arguments("/bin/sh -c {ref}", "1").is_none());
        assert!(watch_command_arguments("", "1").is_none());
        assert!(watch_command_arguments("sh -c {ref}", "1").is_none());
        assert!(watch_command_arguments("Python3 -c {ref}", "1").is_none());
        let watch = PlaybookWatch {
            id: "a".into(),
            title: "A".into(),
            command: "sh;rm {ref}".into(),
        };
        assert!(!watch.is_valid());
    }

    #[test]
    fn watches_are_unique_and_on_enter_is_bounded() {
        let watch = PlaybookWatch {
            id: "a".into(),
            title: "A".into(),
            command: "gh api {ref}".into(),
        };
        assert!(playbook_watches_are_valid(std::slice::from_ref(&watch)));
        assert!(!playbook_watches_are_valid(&[watch.clone(), watch]));
        assert!(
            PlaybookStepOnEnter {
                delay_seconds: 3_600,
                instruction: "Run /investigate on production.".into(),
            }
            .is_valid()
        );
        assert!(
            !PlaybookStepOnEnter {
                delay_seconds: PLAYBOOK_ON_ENTER_DELAY_MAX_SECONDS + 1,
                instruction: "x".into(),
            }
            .is_valid()
        );
    }
}
