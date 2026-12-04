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

/// Why a new watch is refused. Stored watches are never re-judged: these
/// rules apply only where a watch is written or proposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybookWatchRefusal {
    /// The command never reads the waited-for reference, so it would read
    /// the same fact for every Task.
    NoReference,
    /// The id or title names one pull request, issue, run, or commit instead
    /// of the kind of wait, so the watch would read as one Task's.
    NamesOneTask,
    /// A built-in wait kind already reads this.
    DuplicatesBuiltin,
    /// Another watch of the Project already runs this command.
    DuplicatesWatch,
}

impl PlaybookWatchRefusal {
    /// The reason, in words a Playbook author can act on.
    pub fn guidance(self) -> &'static str {
        match self {
            Self::NoReference => {
                "the command must contain {ref}, where TermLoop puts the waited-for reference"
            }
            Self::NamesOneTask => {
                "the id and title must name the kind of wait, never one pull request number, issue key, run ID, or commit"
            }
            Self::DuplicatesBuiltin => {
                "TermLoop already reads GitHub Actions runs, pull requests, and Jira issues itself; name those waits with their own kind"
            }
            Self::DuplicatesWatch => "another watch already runs this command",
        }
    }
}

impl PlaybookWatch {
    /// Whether this watch may be written beside `others`, the Project's
    /// other watches.
    pub fn admission(&self, others: &[PlaybookWatch]) -> Result<(), PlaybookWatchRefusal> {
        if !self.command.contains(PLAYBOOK_WATCH_REFERENCE_PLACEHOLDER) {
            return Err(PlaybookWatchRefusal::NoReference);
        }
        if names_one_item(&self.id) || names_one_item(&self.title) {
            return Err(PlaybookWatchRefusal::NamesOneTask);
        }
        let reads = reference_read(&self.command);
        if [
            PlaybookWaitingOnKind::GithubRun,
            PlaybookWaitingOnKind::PullRequest,
            PlaybookWaitingOnKind::JiraIssue,
        ]
        .into_iter()
        .filter_map(builtin_watch_command)
        .any(|builtin| reference_read(builtin) == reads)
        {
            return Err(PlaybookWatchRefusal::DuplicatesBuiltin);
        }
        let command = normalized_command(&self.command);
        if others
            .iter()
            .any(|other| other.id != self.id && normalized_command(&other.command) == command)
        {
            return Err(PlaybookWatchRefusal::DuplicatesWatch);
        }
        Ok(())
    }

    /// Whether `text`, such as a step's completion criteria, names this
    /// watch by its id as a whole word.
    pub fn is_named_in(&self, text: &str) -> bool {
        let is_id_character =
            |character: char| character.is_ascii_alphanumeric() || matches!(character, '-' | '_');
        text.match_indices(self.id.as_str())
            .any(|(start, matched)| {
                !text[..start]
                    .chars()
                    .next_back()
                    .is_some_and(is_id_character)
                    && !text[start + matched.len()..]
                        .chars()
                        .next()
                        .is_some_and(is_id_character)
            })
    }
}

/// The watches named in at least one of `texts`; the rest are unused and are
/// dropped, since no step would ever wait on them.
pub fn playbook_watches_in_use<'a>(
    watches: &[PlaybookWatch],
    texts: impl IntoIterator<Item = &'a str>,
) -> Vec<PlaybookWatch> {
    let texts = texts.into_iter().collect::<Vec<_>>();
    watches
        .iter()
        .filter(|watch| texts.iter().any(|text| watch.is_named_in(text)))
        .cloned()
        .collect()
}

fn normalized_command(command: &str) -> Vec<&str> {
    command.split_whitespace().collect()
}

/// The arguments up to and including the first one with `{ref}`: what the
/// command reads, without its output selection.
fn reference_read(command: &str) -> Vec<&str> {
    let arguments = normalized_command(command);
    let end = arguments
        .iter()
        .position(|argument| argument.contains(PLAYBOOK_WATCH_REFERENCE_PLACEHOLDER))
        .map_or(arguments.len(), |index| index + 1);
    arguments[..end].to_vec()
}

/// Whether a name carries one item's identity: a pull request number
/// (`pr673`, `#673`), any run of three or more digits, an issue key
/// (`NUCLEUS-3287`), or a commit SHA.
fn names_one_item(name: &str) -> bool {
    let bytes = name.as_bytes();
    let lower = name.to_ascii_lowercase();
    let lower = lower.as_bytes();
    let mut digits = 0;
    for (index, byte) in bytes.iter().enumerate() {
        digits = if byte.is_ascii_digit() { digits + 1 } else { 0 };
        if digits >= 3 {
            return true;
        }
        if !byte.is_ascii_digit() {
            continue;
        }
        let before = &lower[..index];
        let before = before
            .strip_suffix(b"-")
            .or_else(|| before.strip_suffix(b"_"))
            .unwrap_or(before);
        if before.ends_with(b"#")
            || (before.ends_with(b"pr")
                && !before[..before.len() - 2]
                    .last()
                    .is_some_and(u8::is_ascii_alphabetic))
        {
            return true;
        }
    }
    // An issue key: two or more uppercase letters, a hyphen, digits.
    let issue_key = bytes.windows(2).enumerate().any(|(index, pair)| {
        pair[0] == b'-'
            && pair[1].is_ascii_digit()
            && bytes[..index]
                .iter()
                .rev()
                .take_while(|byte| byte.is_ascii_alphanumeric())
                .filter(|byte| byte.is_ascii_uppercase())
                .count()
                >= 2
    });
    let sha = name
        .split(|character: char| !character.is_ascii_hexdigit())
        .any(|run| run.len() >= 7 && run.bytes().any(|byte| byte.is_ascii_digit()));
    issue_key || sha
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

    fn watch(id: &str, title: &str, command: &str) -> PlaybookWatch {
        PlaybookWatch {
            id: id.into(),
            title: title.into(),
            command: command.into(),
        }
    }

    #[test]
    fn a_new_watch_reads_its_reference_and_names_a_kind_of_wait() {
        let generic = watch(
            "ci-check-runs",
            "CI check runs",
            "gh api repos/o/r/commits/{ref}/check-runs --jq .check_runs[].conclusion",
        );
        assert_eq!(generic.admission(&[]), Ok(()));
        let mut no_reference = generic.clone();
        no_reference.command = "gh api repos/o/r/actions/runs".into();
        assert_eq!(
            no_reference.admission(&[]),
            Err(PlaybookWatchRefusal::NoReference)
        );
        for (id, title) in [
            ("pr673-build-gate", "Build gate"),
            ("build-gate", "PR 673 build-gate status"),
            ("build-gate", "PR #673 checks"),
            ("pr-7-gate", "Gate"),
            ("gate", "NUCLEUS-3287 gate"),
            ("gate", "Checks at 1c721ba7"),
        ] {
            assert_eq!(
                watch(id, title, &generic.command).admission(&[]),
                Err(PlaybookWatchRefusal::NamesOneTask),
                "{id} / {title}"
            );
        }
        for (id, title) in [
            ("deploy-v2", "Deploy v2 slot"),
            ("sprint-gate", "Sprint gate"),
        ] {
            assert_eq!(watch(id, title, &generic.command).admission(&[]), Ok(()));
        }
    }

    #[test]
    fn a_new_watch_never_repeats_a_builtin_or_another_watch() {
        assert_eq!(
            watch(
                "pr-state",
                "PR state",
                "gh pr view {ref} --json state,statusCheckRollup"
            )
            .admission(&[]),
            Err(PlaybookWatchRefusal::DuplicatesBuiltin)
        );
        assert_eq!(
            watch(
                "jira-status",
                "Jira status",
                "acli  jira workitem view {ref} --json"
            )
            .admission(&[]),
            Err(PlaybookWatchRefusal::DuplicatesBuiltin)
        );
        let slot = watch(
            "slot",
            "Slot state",
            "az webapp show -n {ref} --query state",
        );
        let copy = watch(
            "slot-copy",
            "Slot",
            "az webapp  show -n {ref} --query state",
        );
        assert_eq!(
            copy.admission(std::slice::from_ref(&slot)),
            Err(PlaybookWatchRefusal::DuplicatesWatch)
        );
        assert_eq!(slot.admission(std::slice::from_ref(&slot)), Ok(()));
    }

    #[test]
    fn only_watches_a_step_names_stay_in_use() {
        let slot = watch(
            "slot",
            "Slot state",
            "az webapp show -n {ref} --query state",
        );
        let gate = watch("build-gate", "Build gate", "gh api {ref}");
        assert!(slot.is_named_in("Read the `slot` watch."));
        assert!(!slot.is_named_in("The slot-swap finished."));
        assert!(!gate.is_named_in("pr673-build-gate"));
        assert_eq!(
            playbook_watches_in_use(
                &[slot.clone(), gate],
                ["Done when watch slot reads Running.", "Merged."]
            ),
            [slot]
        );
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
