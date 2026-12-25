//! Pure Project delivery Playbook values.
//!
//! A Playbook is one user-owned current document per Project: the ordered
//! stages a Task completes on its way to done, plus the pipelines the Project
//! keeps but is not walking. Each stage names the Routine that evaluates it.
//!
//! A Task's *position* on the pipeline is never stored. What is stored is the
//! current completion verdict for each stage and Task, not a run log —
//! and position is derived from those answers by `pipeline_position`.

pub const PLAYBOOK_MILESTONES_MAX: usize = 24;
pub const PLAYBOOK_ENTRY_ID_MAX_BYTES: usize = 64;
pub const PLAYBOOK_TITLE_MAX_BYTES: usize = 120;
pub const PLAYBOOK_APPROVER_MAX_BYTES: usize = 120;
pub const PLAYBOOK_ROUTINE_ID_MAX_BYTES: usize = 64;
pub const PLAYBOOK_PIPELINE_NAME_MAX_BYTES: usize = 120;
/// Kept pipelines beside the active one. A Project switches between a handful
/// of delivery paths; this bounds the document, not the user's patience.
pub const PLAYBOOK_SAVED_PIPELINES_MAX: usize = 16;
pub const PLAYBOOK_RETRY_DELAY_MIN_SECONDS: u64 = 60;
pub const PLAYBOOK_RETRY_DELAY_MAX_SECONDS: u64 = 86_400;
/// One short factual sentence per verdict. Evidence explains an answer; it is
/// never a place to park raw external content.
pub const PLAYBOOK_EVIDENCE_MAX_BYTES: usize = 600;
pub const PLAYBOOK_TECHNICAL_ERROR_NEEDS_MAX_BYTES: usize = 120;
/// A Git branch name a deterministic pull-request check may filter by.
pub const PLAYBOOK_BASE_BRANCH_MAX_BYTES: usize = 255;
/// The condition under which a step sends its Task back to an earlier step.
pub const PLAYBOOK_REWIND_WHEN_MAX_BYTES: usize = 2048;
/// How many times one step may send one Task back before it stops and asks.
pub const PLAYBOOK_REWIND_MAX_TIMES: u32 = 10;
/// A provider model name a step's evaluator launches with.
pub const PLAYBOOK_EVALUATOR_MODEL_MAX_BYTES: usize = 80;
/// An IANA time zone name an active-hours window is read in.
pub const PLAYBOOK_TIME_ZONE_MAX_BYTES: usize = 64;
pub const MINUTES_PER_DAY: u16 = 24 * 60;
/// The furthest ahead an evaluator may declare a waiting step's action due.
pub const PLAYBOOK_DUE_IN_MAX_SECONDS: u64 = 7 * 86_400;
/// The short excerpt kept of the Steward's latest request to a Task Agent.
pub const PLAYBOOK_STEWARD_REQUEST_SUMMARY_MAX_BYTES: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookGateKind {
    Automatic,
    Human,
}

/// One stop on the Project's delivery path. Whether a Task has passed it is
/// the stored verdict of its Routine, never a position stored on the Task.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookMilestone {
    pub id: String,
    pub title: String,
    pub gate: PlaybookGateKind,
    /// The Routine that evaluates this stage. Its run decides whether a Task
    /// has passed; several steps may share one Routine because the Routine
    /// holds the capability and the step holds the completion policy.
    pub routine_id: String,
    /// How long to wait before evaluating an incomplete Task again.
    pub retry_delay_seconds: u64,
    /// Human gates only: who may satisfy the gate. Advisory identity text;
    /// enforcement stays with the Steward's built-in gate rules.
    #[serde(default)]
    pub approver: Option<String>,
    /// An optional fact TermLoop can read itself from the Task branch's pull
    /// request before asking the step's Routine. `None` for every step whose
    /// completion is anything else, and for documents written before it.
    #[serde(default)]
    pub deterministic_check: Option<PlaybookDeterministicCheck>,
    /// What the Task's own Agent may do when it reports reaching this step.
    /// Documents written before agent reports default to `Signal`.
    #[serde(default)]
    pub agent_report: PlaybookAgentReportPolicy,
    /// When this step's evaluator observes `when`, the Task is sent back to an
    /// earlier step instead of waiting here. `None` for every step that never
    /// sends a Task back, and for documents written before it.
    #[serde(default)]
    pub rewind: Option<PlaybookStepRewind>,
    /// Opt-in: once a Task has passed this step, a newer pull request from
    /// its branch sends it back here from whichever later step it stands at,
    /// and later pull request checks follow the pull request this step
    /// passed with. `false` for documents written before it.
    #[serde(default)]
    pub restart_on_new_pull_request: bool,
    /// Opt-in: once a Task has passed this step, TermLoop keeps reading its
    /// pull request until that is merged or closed, and failing CI, a merge
    /// conflict or new review feedback sends the Task back here from
    /// whichever later step it stands at.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_watching: bool,
    /// The models this step's evaluator launches with, overriding the
    /// Project's Playbook evaluator settings for this step alone. `None` for
    /// every step that follows the Project setting, and for documents written
    /// before it.
    #[serde(default)]
    pub evaluator_models: Option<PlaybookStepEvaluatorModels>,
    /// The Team agent that decides this step for a Task without an Agent of
    /// its own, in place of the Project's agent and `evaluator_models`.
    /// `None` for every step that follows the Project setting, and for
    /// documents written before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_agent_id: Option<String>,
    /// The Team agent that may change the pull request after this step's own
    /// agent blocked it. Never the agent that decides the step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixer_team_agent_id: Option<String>,
    /// What the fixer does at this step. `None` resolves what the step's own
    /// agent reported, and only a step with a fixer has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixer_job: Option<crate::PlaybookStepFixerJob>,
    /// The hours this step is checked in, replacing the Playbook's own
    /// window for this step. `None` follows the Playbook.
    #[serde(default)]
    pub active_hours: Option<PlaybookActiveHours>,
    /// When a waiting finding at this step is handed to the Steward.
    /// Documents written before it hand over only changed findings.
    #[serde(default)]
    pub steward_delivery: PlaybookStewardDelivery,
    /// What TermLoop asks the Task Agent to do once the Task has stood at
    /// this step for a while. `None` for every step that only observes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_enter: Option<crate::PlaybookStepOnEnter>,
    /// The Check the question was copied from. For people only: the step is
    /// judged by its own fields, and the Check may be gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_id: Option<String>,
    /// Where a yes and a no lead. The defaults walk the steps in order, and
    /// a document with only those is stored exactly as before exits existed.
    #[serde(default, skip_serializing_if = "crate::PlaybookYesExit::is_default")]
    pub on_yes: crate::PlaybookYesExit,
    #[serde(default, skip_serializing_if = "crate::PlaybookNoExit::is_default")]
    pub on_no: crate::PlaybookNoExit,
    /// What TermLoop does once the step was answered. A document without any
    /// is stored exactly as before actions existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_yes_actions: Vec<crate::PlaybookStepAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_no_actions: Vec<crate::PlaybookStepAction>,
    /// How the first runs of its agents went and what they taught. Written by
    /// TermLoop itself, beside the document's revisions. A step without any
    /// is stored exactly as before trials existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trials: Vec<crate::PlaybookStepTrial>,
}

/// When a step's unpassed verdict is handed to the Steward.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookStewardDelivery {
    /// Only a finding the Steward has not already handled: new evidence, or
    /// an action the evaluator declared due has come due.
    #[default]
    OnChange,
    /// Every unpassed check, even when its evidence repeats one the Steward
    /// already handled.
    EveryCheck,
}

/// A daily window of wall-clock hours in one time zone. Outside it, a step's
/// automatic checks wait for the window to open; a verdict already stored
/// stays. `start_minute > end_minute` spans midnight.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookActiveHours {
    /// Minutes since local midnight the window opens, `0..1440`.
    pub start_minute: u16,
    /// Minutes since local midnight the window closes, `0..1440`, exclusive.
    pub end_minute: u16,
    /// The IANA zone the hours are read in, such as `Europe/Berlin`. Whether
    /// the zone exists is checked where the time zone database lives.
    pub time_zone: String,
    /// The days the window opens on, read in `time_zone`; `None` opens it
    /// every day. A window spanning midnight belongs to the day it opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekdays: Option<Vec<PlaybookWeekday>>,
}

/// One day of the week, as a window's opening day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookWeekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl PlaybookWeekday {
    pub const ALL: [Self; 7] = [
        Self::Monday,
        Self::Tuesday,
        Self::Wednesday,
        Self::Thursday,
        Self::Friday,
        Self::Saturday,
        Self::Sunday,
    ];

    /// The day `days_from_monday` (taken modulo 7) days after a Monday.
    pub fn from_monday_offset(days_from_monday: u32) -> Self {
        Self::ALL[(days_from_monday % 7) as usize]
    }

    fn monday_offset(self) -> u32 {
        self as u32
    }
}

impl PlaybookActiveHours {
    pub fn is_valid(&self) -> bool {
        self.start_minute < MINUTES_PER_DAY
            && self.end_minute < MINUTES_PER_DAY
            // An empty window would never open; a full day needs no window.
            && self.start_minute != self.end_minute
            && !self.time_zone.is_empty()
            && self.time_zone.len() <= PLAYBOOK_TIME_ZONE_MAX_BYTES
            && self.time_zone.chars().all(|character| {
                character.is_ascii_alphanumeric() || matches!(character, '/' | '_' | '-' | '+')
            })
            // A window that never opens is a disabled step, not a schedule.
            && self.weekdays.as_ref().is_none_or(|days| {
                !days.is_empty()
                    && days
                        .iter()
                        .enumerate()
                        .all(|(index, day)| !days[..index].contains(day))
            })
    }

    fn opens_on(&self, day: PlaybookWeekday) -> bool {
        self.weekdays
            .as_ref()
            .is_none_or(|days| days.contains(&day))
    }

    /// Whether `minute_of_day` on `weekday` falls inside the window. The part
    /// of a window after midnight belongs to the previous day's opening.
    pub fn contains(&self, weekday: PlaybookWeekday, minute_of_day: u16) -> bool {
        let yesterday = PlaybookWeekday::from_monday_offset(weekday.monday_offset() + 6);
        if self.start_minute < self.end_minute {
            self.opens_on(weekday) && (self.start_minute..self.end_minute).contains(&minute_of_day)
        } else {
            (minute_of_day >= self.start_minute && self.opens_on(weekday))
                || (minute_of_day < self.end_minute && self.opens_on(yesterday))
        }
    }

    /// Whole minutes from `minute_of_day` on `weekday` until the window next
    /// opens; `0` while it is open.
    pub fn minutes_until_open(&self, weekday: PlaybookWeekday, minute_of_day: u16) -> u32 {
        if self.contains(weekday, minute_of_day) {
            return 0;
        }
        let minute = u32::from(minute_of_day);
        let start = u32::from(self.start_minute);
        (0..=7u32)
            .filter(|days| *days > 0 || start > minute)
            .find(|days| {
                self.opens_on(PlaybookWeekday::from_monday_offset(
                    weekday.monday_offset() + days,
                ))
            })
            .map_or(0, |days| days * u32::from(MINUTES_PER_DAY) + start - minute)
    }
}

/// A step's own evaluator model per provider. The evaluator keeps the
/// provider of the Agent it forks, so the step names a model for each
/// provider it cares about; a provider left `None` follows the Project
/// setting.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookStepEvaluatorModels {
    #[serde(default)]
    pub codex_model: Option<String>,
    #[serde(default)]
    pub claude_model: Option<String>,
}

impl PlaybookStepEvaluatorModels {
    /// The step's model for `agent_id`, when it names one.
    pub fn model_for(&self, agent_id: &str) -> Option<&str> {
        match agent_id {
            "codex" => self.codex_model.as_deref(),
            "claude" => self.claude_model.as_deref(),
            _ => None,
        }
    }

    /// At least one provider is overridden, so a step that follows the
    /// Project for every provider stores `None` instead of an empty value.
    pub fn is_valid(&self) -> bool {
        let models = [&self.codex_model, &self.claude_model];
        models.iter().any(|model| model.is_some())
            && models.iter().all(|model| {
                model.as_deref().is_none_or(|model| {
                    !model.trim().is_empty()
                        && model.len() <= PLAYBOOK_EVALUATOR_MODEL_MAX_BYTES
                        && !model.chars().any(char::is_control)
                })
            })
    }
}

/// A step's rule for sending its Task back to an earlier step of the same
/// pipeline, for example when a fix pull request reopens work that already
/// passed review and merge.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookStepRewind {
    /// The earlier step the Task returns to. It and every later step the Task
    /// passed before this one are asked again.
    pub to_milestone_id: String,
    /// The observable condition, in plain language, that sends the Task back.
    pub when: String,
    /// How many times this step may send one Task back. Once reached, a
    /// further send-back is recorded as blocked so a human decides.
    pub max_times: u32,
}

/// How a Task Agent's own report that it reached a step is treated.
///
/// An Agent's report is a claim about its own work, not independent proof.
/// `Signal` only brings the step's evaluation forward; `Trusted` records the
/// claim as the verdict and is never available on a human gate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookAgentReportPolicy {
    /// The Task Agent cannot report this step.
    Off,
    /// The report asks the step's evaluator to check now, with the Agent's
    /// claim attached as unverified context.
    #[default]
    Signal,
    /// The report passes the step without independent evaluation.
    Trusted,
}

/// The pull-request state a deterministic step check reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookDeterministicCheckKind {
    /// Exactly one open, non-draft pull request from the Task branch.
    PullRequestOpen,
    /// Exactly one open pull request from the Task branch whose checks pass.
    PullRequestChecksPassing,
    /// Exactly one merged pull request from the Task branch.
    PullRequestMerged,
    /// The Task branch has at least one commit of its own, counted from where
    /// it left its base. Read from local Git; the commits need not be pushed.
    BranchCommitted,
    /// The Task's change has reached the branch named by `base_branch`,
    /// whichever way each pull request that carried it was merged. Answered
    /// from the landings a pull-request Task Source recorded.
    ChangeReachedBranch,
}

/// A step's completion expressed as the Task branch's own pull request state.
/// It is read fresh from the Git host; it never consults a display cache.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookDeterministicCheck {
    pub kind: PlaybookDeterministicCheckKind,
    /// Only pull requests targeting exactly this branch count. `None` accepts
    /// any target branch.
    #[serde(default)]
    pub base_branch: Option<String>,
}

/// Who produced a stored verdict.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookStepEvaluator {
    /// TermLoop read the Git host itself.
    Deterministic,
    /// The step's Routine evaluated it.
    #[default]
    Routine,
    /// The Task's own Agent reported it under a `Trusted` step policy.
    Agent,
    /// The user set the Task's position from Task details.
    User,
}

/// Why a step with a deterministic check was answered by its Routine instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookDeterministicFallback {
    NoTaskBranch,
    UnsupportedRepository,
    ProviderUnavailable,
    Unauthorized,
    Offline,
    RateLimited,
    Timeout,
    ProviderFailure,
    MultipleMatches,
    ChecksUnsupported,
    /// Local Git could not count the Task branch's own commits.
    CommitsUnavailable,
    /// Only an agent can tell whether a later pull request is this change.
    ChangeComparison,
}

/// The one current Playbook document for a Project. Replace-only: updates
/// carry the complete next document and the expected document revision.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookConfiguration {
    pub project_id: String,
    pub revision: u64,
    /// Which of the Project's pipelines the Tasks are walking. Never empty, and
    /// never also present in `saved_pipelines`: a pipeline is either the one in
    /// use or one of the ones kept.
    #[serde(default = "default_pipeline_name")]
    pub active_pipeline_name: String,
    /// The active pipeline's stages.
    #[serde(default)]
    pub milestones: Vec<PlaybookMilestone>,
    /// The Project's other pipelines, kept whole so switching away from one
    /// never destroys it.
    #[serde(default)]
    pub saved_pipelines: Vec<PlaybookPipeline>,
    /// The hours every step is checked in, unless a step names its own.
    /// `None` checks around the clock.
    #[serde(default)]
    pub active_hours: Option<PlaybookActiveHours>,
    /// The Project's own read-only watches a waiting step may name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watches: Vec<crate::PlaybookWatch>,
    /// How often exits may bring one Task into the same step. `None` is
    /// `PLAYBOOK_STEP_ENTRIES_DEFAULT`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_step_entries: Option<u32>,
    /// How a change travels from one tracked branch to the next. `None` is
    /// not said, and behaves as a Playbook always did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_path: Option<PlaybookChangePath>,
    /// Set while each branch the change reaches starts a line of steps of its
    /// own. `None` walks all steps as one chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub independent_lines: Option<crate::PlaybookIndependentLines>,
    pub updated_at_epoch_ms: u64,
}

/// How a change travels from one tracked branch to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookChangePath {
    /// The first merge is the end.
    SingleBranch,
    /// One pull request from a tracked branch to the next carries many
    /// changes.
    ReleasePullRequest,
    /// Each change reaches the next branch in a pull request of its own.
    PullRequestPerChange,
    /// People merge one tracked branch into the next without a pull request.
    DirectMerge,
}

/// A named delivery path a Project can switch to. Its stages keep their own
/// Routine references, so switching back finds the same Routines still there.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookPipeline {
    pub name: String,
    #[serde(default)]
    pub milestones: Vec<PlaybookMilestone>,
}

/// The current completion verdict for one pipeline stage and Task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookStepVerdict {
    /// The Routine observed evidence that this Task completed the stage.
    Passed,
    /// The Routine looked and could not prove it yet.
    Waiting,
    /// The Routine could not inspect a required source or execute its check.
    /// This never advances the Task and remains distinct from ordinary waiting.
    Blocked,
}

/// One Task's current verdict for one stage of the pipeline it is walking.
///
/// This is current state, not history: a later run replaces the row rather than
/// appending to it. Rows exist only for the active pipeline, so a stage is
/// identified by its milestone ID alone; the evaluating Routine is recorded so
/// reusing an ID with another Routine invalidates the old verdict.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookStepProgress {
    pub task_id: String,
    pub milestone_id: String,
    pub routine_id: String,
    pub verdict: PlaybookStepVerdict,
    /// Why the Routine reported this verdict, in its own words.
    #[serde(default)]
    pub evidence: String,
    pub decided_at_epoch_ms: u64,
    /// When this stage may be evaluated for this Task again. `None` once the
    /// Task has passed: a passed step is not re-evaluated.
    #[serde(default)]
    pub next_attempt_at_epoch_ms: Option<u64>,
    /// Who produced this verdict. Rows written before deterministic checks
    /// existed were all Routine answers.
    #[serde(default)]
    pub evaluator: PlaybookStepEvaluator,
    /// Set only on a Routine answer to a step whose deterministic check could
    /// not decide.
    #[serde(default)]
    pub deterministic_fallback: Option<PlaybookDeterministicFallback>,
    /// How many times this step has sent this Task back to an earlier step.
    /// Current state carried across this row's replacements, not a history.
    #[serde(default)]
    pub rewind_count: u32,
    /// The pull request this step passed with, recorded only for a step that
    /// restarts on a new pull request. Later pull request checks follow it,
    /// and a newer one sends the Task back to this step.
    #[serde(default)]
    pub pull_request_number: Option<u64>,
    /// When the action this unpassed step waits for comes due, as the
    /// evaluator declared it. Once reached, the next check hands its finding
    /// to the Steward even when the evidence text did not change.
    #[serde(default)]
    pub due_at_epoch_ms: Option<u64>,
    /// The Steward's latest request to this Task's Agent while the Task stood
    /// at this step, and how many it sent. Current state carried across this
    /// row's replacements, never a log.
    #[serde(default)]
    pub steward_request: Option<PlaybookStewardRequest>,
    #[serde(default)]
    pub steward_request_count: u32,
    /// The one thing this unpassed step waits for, as its evaluator named it.
    /// A waiting finding's identity follows it, never the evidence wording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<crate::PlaybookWaitingOn>,
    /// When the Task's current unbroken wait at this step began. Carried
    /// across this row's unpassed replacements; cleared by a pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_since_epoch_ms: Option<u64>,
    /// When TermLoop sent this step's `on_enter` request during the current
    /// wait. Carried like `waiting_since_epoch_ms`, so it is sent once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_enter_sent_at_epoch_ms: Option<u64>,
    /// The repeated-answer backoff this answer chose, kept apart from its
    /// next attempt so a nearer due time or a nudge never shortens the next
    /// backoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backoff_delay_ms: Option<u64>,
    /// The pull request head commit this evaluator-reported answer was given
    /// to check, for a Task imported from a pull request. Once that pull
    /// request's head moves to another commit the answer no longer counts
    /// and the step is checked again. `None` for every other answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_head_oid: Option<String>,
    /// Who gave this answer by hand and the reason they gave. Set only on a
    /// `User` answer; rows written before attribution existed have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand_decision: Option<crate::PlaybookHandDecision>,
    /// The agent that answered may run commands, but its Project had no run
    /// environment turned on, so it only read and ran nothing. Said with the
    /// answer; it never decides whether the answer still counts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reading_only: bool,
    /// What an agent's unpassed answer was given for, so it can stand for as
    /// long as none of that changes, also across a daemon restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_for: Option<PlaybookAnsweredFor>,
    /// Set while this unpassed row says that the step could not be answered,
    /// which is no answer to its question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub technical_error: Option<PlaybookTechnicalError>,
}

/// Why the step's evidence is a technical problem a person has to fix.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookTechnicalError {
    /// The service or tool that was missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<String>,
    /// Since when every try ended this way.
    pub since_epoch_ms: u64,
}

/// Hashes of what one answer depended on. They only ever say "the same" or
/// "not known to be the same"; core decides what goes into each.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookAnsweredFor {
    /// The commit, the step, and the agent.
    pub question: u64,
    /// `None` for each that could not be read.
    pub pull_request: Option<u64>,
    pub ci_results: Option<u64>,
    pub review_feedback: Option<u64>,
    /// The pull request's state and review decision.
    pub standing: Option<u64>,
    /// The run judges a branch as it is now rather than one fixed commit.
    pub follows_branch: bool,
    /// The agent could also look outside.
    pub asks_outside: bool,
}

/// How the Steward reached a Task's Agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookStewardRequestKind {
    /// A message delivered to the running Task Agent.
    Message,
    /// A Task Agent the Steward started with an initial request.
    AgentStart,
}

/// The Steward's latest request to a Task's Agent at one step.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookStewardRequest {
    pub kind: PlaybookStewardRequestKind,
    pub session_id: String,
    /// The request's opening words, bounded.
    pub summary: String,
    pub sent_at_epoch_ms: u64,
}

impl PlaybookStewardRequest {
    pub fn is_valid(&self) -> bool {
        !self.session_id.trim().is_empty()
            && self.session_id.len() <= 128
            && self.summary.len() <= PLAYBOOK_STEWARD_REQUEST_SUMMARY_MAX_BYTES
    }
}

/// Where one Task stands on a pipeline, derived from its stored answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybookPosition {
    /// The Task is waiting at this milestone index; it has passed every
    /// earlier one.
    At(usize),
    /// Every stage has a `passed` verdict.
    Done,
    /// An exit ended the walk before done; a person decides how to continue.
    /// Only a Task with a route can stand here.
    Stopped,
}

/// What a document written before pipelines had names calls its only pipeline.
fn default_pipeline_name() -> String {
    "Pipeline".to_string()
}

/// Where a Task stands on `milestones`, given the answers stored for it.
///
/// The pipeline is walked in order and the first stage this Task has not passed
/// is where it stands. An empty pipeline has no waiting position.
pub fn pipeline_position(
    milestones: &[PlaybookMilestone],
    answers: &[&PlaybookStepProgress],
) -> PlaybookPosition {
    for (index, milestone) in milestones.iter().enumerate() {
        let passed = answers.iter().any(|answer| {
            answer.milestone_id == milestone.id
                && answer.routine_id == milestone.routine_id
                && answer.verdict == PlaybookStepVerdict::Passed
        });
        if !passed {
            return PlaybookPosition::At(index);
        }
    }
    PlaybookPosition::Done
}

impl PlaybookStepProgress {
    pub fn is_valid(&self) -> bool {
        !self.task_id.trim().is_empty()
            && self.task_id.len() <= 256
            && valid_entry_id(&self.milestone_id)
            && valid_routine_reference(&self.routine_id)
            && valid_optional_text(&self.evidence, PLAYBOOK_EVIDENCE_MAX_BYTES)
            && self
                .steward_request
                .as_ref()
                .is_none_or(PlaybookStewardRequest::is_valid)
            && self.technical_error.as_ref().is_none_or(|error| {
                self.verdict != PlaybookStepVerdict::Passed
                    && error.needs.as_deref().is_none_or(|needs| {
                        !needs.trim().is_empty()
                            && needs.len() <= PLAYBOOK_TECHNICAL_ERROR_NEEDS_MAX_BYTES
                    })
            })
            && self
                .reviewed_head_oid
                .as_deref()
                .is_none_or(crate::valid_commit_oid)
            // Only a person's answer names who gave it.
            && self.hand_decision.as_ref().is_none_or(|decision| {
                self.evaluator == PlaybookStepEvaluator::User && decision.is_valid()
            })
            // A fallback explains why the Routine answered; a deterministic
            // answer has none.
            && (self.evaluator == PlaybookStepEvaluator::Routine
                || (self.deterministic_fallback.is_none() && !self.reading_only))
            && match self.verdict {
                // A passed step is never evaluated again, so a retry time on
                // one would let the engine act on it twice.
                PlaybookStepVerdict::Passed => self.next_attempt_at_epoch_ms.is_none(),
                PlaybookStepVerdict::Waiting | PlaybookStepVerdict::Blocked => {
                    self.next_attempt_at_epoch_ms.is_some()
                }
            }
    }
}

impl PlaybookPipeline {
    pub fn is_valid(&self) -> bool {
        valid_required_text(&self.name, PLAYBOOK_PIPELINE_NAME_MAX_BYTES)
            && self.milestones.len() <= PLAYBOOK_MILESTONES_MAX
            && self.milestones.iter().all(PlaybookMilestone::is_valid)
            && unique_ids(self.milestones.iter().map(|milestone| &milestone.id))
            && rewinds_point_backward(&self.milestones)
    }
}

impl PlaybookMilestone {
    pub fn is_valid(&self) -> bool {
        valid_routine_reference(&self.routine_id)
            && (PLAYBOOK_RETRY_DELAY_MIN_SECONDS..=PLAYBOOK_RETRY_DELAY_MAX_SECONDS)
                .contains(&self.retry_delay_seconds)
            && valid_entry_id(&self.id)
            && valid_required_text(&self.title, PLAYBOOK_TITLE_MAX_BYTES)
            && match (&self.gate, &self.approver) {
                (PlaybookGateKind::Human, Some(approver)) => {
                    valid_required_text(approver, PLAYBOOK_APPROVER_MAX_BYTES)
                }
                (PlaybookGateKind::Human, None) => false,
                (PlaybookGateKind::Automatic, approver) => approver.is_none(),
            }
            && match (&self.gate, &self.deterministic_check) {
                (_, None) => true,
                // A pull-request read cannot establish a named person's
                // approval, so a human gate never carries one.
                (PlaybookGateKind::Human, Some(_)) => false,
                (PlaybookGateKind::Automatic, Some(check)) => check.is_valid(),
            }
            // An Agent cannot approve on behalf of a named person.
            && !(self.gate == PlaybookGateKind::Human
                && self.agent_report == PlaybookAgentReportPolicy::Trusted)
            // Only an evaluator observes a send-back condition; a named
            // person's approval is never reinterpreted as one.
            && match &self.rewind {
                None => true,
                Some(rewind) => self.gate == PlaybookGateKind::Automatic && rewind.is_valid(),
            }
            // A pull request cannot stand in for a named person's approval.
            && !((self.restart_on_new_pull_request || self.keep_watching)
                && self.gate == PlaybookGateKind::Human)
            && self
                .evaluator_models
                .as_ref()
                .is_none_or(PlaybookStepEvaluatorModels::is_valid)
            && self
                .team_agent_id
                .as_deref()
                .is_none_or(crate::valid_team_agent_id)
            && self
                .check_id
                .as_deref()
                .is_none_or(crate::valid_playbook_check_id)
            && self.fixer_team_agent_id.as_deref().is_none_or(|fixer| {
                crate::valid_team_agent_id(fixer) && self.team_agent_id.as_deref() != Some(fixer)
            })
            && self
                .fixer_job
                .as_ref()
                .is_none_or(|job| self.fixer_team_agent_id.is_some() && job.is_valid())
            && self
                .active_hours
                .as_ref()
                .is_none_or(PlaybookActiveHours::is_valid)
            && self
                .on_enter
                .as_ref()
                .is_none_or(crate::PlaybookStepOnEnter::is_valid)
            && crate::playbook_actions_problem(&self.on_yes_actions).is_none()
            && crate::playbook_actions_problem(&self.on_no_actions).is_none()
            && !crate::playbook_no_waits_and_leaves(&self.on_no, &self.on_no_actions)
            && self.trials.iter().all(crate::PlaybookStepTrial::is_valid)
            && self.trials.iter().enumerate().all(|(index, trial)| {
                !self.trials[..index]
                    .iter()
                    .any(|earlier| earlier.action == trial.action)
            })
            // Whether an exit's step exists is a rule about the whole
            // pipeline, checked when it is saved.
            && match &self.on_yes {
                crate::PlaybookYesExit::GoTo { milestone_id } => valid_entry_id(milestone_id),
                _ => true,
            }
            && match &self.on_no {
                crate::PlaybookNoExit::GoTo { milestone_id } => valid_entry_id(milestone_id),
                _ => true,
            }
    }
}

impl PlaybookStepRewind {
    pub fn is_valid(&self) -> bool {
        valid_entry_id(&self.to_milestone_id)
            && valid_required_multiline_text(&self.when, PLAYBOOK_REWIND_WHEN_MAX_BYTES)
            && (1..=PLAYBOOK_REWIND_MAX_TIMES).contains(&self.max_times)
    }
}

/// Every send-back in `milestones` names a step strictly before its own, so
/// the walk can never loop forward into itself.
fn rewinds_point_backward(milestones: &[PlaybookMilestone]) -> bool {
    milestones.iter().enumerate().all(|(index, milestone)| {
        milestone.rewind.as_ref().is_none_or(|rewind| {
            milestones[..index]
                .iter()
                .any(|earlier| earlier.id == rewind.to_milestone_id)
        })
    })
}

impl PlaybookDeterministicCheck {
    pub fn is_valid(&self) -> bool {
        // Commits are counted from the Task branch's own base, so naming
        // another target would describe a different question.
        if self.kind == PlaybookDeterministicCheckKind::BranchCommitted {
            return self.base_branch.is_none();
        }
        // "Reached" is only a question about one named branch.
        if self.kind == PlaybookDeterministicCheckKind::ChangeReachedBranch
            && self.base_branch.is_none()
        {
            return false;
        }
        self.base_branch.as_deref().is_none_or(|branch| {
            !branch.is_empty()
                && branch.len() <= PLAYBOOK_BASE_BRANCH_MAX_BYTES
                && !branch
                    .chars()
                    .any(|character| character.is_control() || character.is_whitespace())
        })
    }
}

impl PlaybookConfiguration {
    pub fn is_valid(&self) -> bool {
        !self.project_id.trim().is_empty()
            && self.revision > 0
            && self.milestones.len() <= PLAYBOOK_MILESTONES_MAX
            && self.milestones.iter().all(PlaybookMilestone::is_valid)
            && unique_ids(self.milestones.iter().map(|milestone| &milestone.id))
            && rewinds_point_backward(&self.milestones)
            && valid_required_text(&self.active_pipeline_name, PLAYBOOK_PIPELINE_NAME_MAX_BYTES)
            && self.saved_pipelines.len() <= PLAYBOOK_SAVED_PIPELINES_MAX
            && self.saved_pipelines.iter().all(PlaybookPipeline::is_valid)
            // One name, one pipeline: two paths a user cannot tell apart on the
            // board could not be switched between with any confidence.
            && unique_ids(
                std::iter::once(&self.active_pipeline_name)
                    .chain(self.saved_pipelines.iter().map(|pipeline| &pipeline.name)),
            )
            && self
                .active_hours
                .as_ref()
                .is_none_or(PlaybookActiveHours::is_valid)
            && crate::playbook_watches_are_valid(&self.watches)
            && self
                .max_step_entries
                .is_none_or(|max| (1..=crate::PLAYBOOK_STEP_ENTRIES_MAX).contains(&max))
            && self
                .independent_lines
                .as_ref()
                .is_none_or(|lines| lines.added.len() <= PLAYBOOK_MILESTONES_MAX)
    }

    /// The last branch a step before `step_id` waits for the change to be on:
    /// what comes after it is about the change as it landed there.
    pub fn last_awaited_branch_before(&self, step_id: &str) -> Option<&str> {
        self.milestones
            .iter()
            .take_while(|step| step.id != step_id)
            .filter_map(|step| step.deterministic_check.as_ref())
            .filter(|check| {
                matches!(
                    check.kind,
                    PlaybookDeterministicCheckKind::ChangeReachedBranch
                        | PlaybookDeterministicCheckKind::PullRequestMerged
                )
            })
            .filter_map(|check| check.base_branch.as_deref())
            .last()
    }

    /// How often exits may bring one Task into the same step.
    pub fn step_entries_max(&self) -> u32 {
        self.max_step_entries
            .unwrap_or(crate::PLAYBOOK_STEP_ENTRIES_DEFAULT)
    }

    /// The window `milestone` is checked in: its own, else the Playbook's.
    pub fn active_hours_for<'a>(
        &'a self,
        milestone: &'a PlaybookMilestone,
    ) -> Option<&'a PlaybookActiveHours> {
        milestone
            .active_hours
            .as_ref()
            .or(self.active_hours.as_ref())
    }

    /// Every stage in the document, active or kept. Referential checks run
    /// over all of them: a kept pipeline naming a deleted Routine would break
    /// the moment the user switched back to it.
    pub fn all_milestones(&self) -> impl Iterator<Item = &PlaybookMilestone> {
        self.milestones.iter().chain(
            self.saved_pipelines
                .iter()
                .flat_map(|pipeline| pipeline.milestones.iter()),
        )
    }

    /// Whether stored progress still describes a stage in the active pipeline.
    /// Progress for removed stages is not retained because position is only
    /// meaningful on the path a Task is walking.
    pub fn progress_matches_current_step(&self, progress: &PlaybookStepProgress) -> bool {
        self.milestones.iter().any(|milestone| {
            milestone.id == progress.milestone_id && milestone.routine_id == progress.routine_id
        })
    }
}

/// The Routine a step points at. Existence is a store-level check because the
/// Routine lives outside this document; the value itself is only bounded here.
fn valid_routine_reference(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= PLAYBOOK_ROUTINE_ID_MAX_BYTES
}

fn valid_entry_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= PLAYBOOK_ENTRY_ID_MAX_BYTES
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

fn valid_required_text(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max_bytes && !value.chars().any(char::is_control)
}

fn valid_required_multiline_text(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty() && valid_optional_text(value, max_bytes)
}

fn valid_optional_text(value: &str, max_bytes: usize) -> bool {
    value.len() <= max_bytes
        && (value.is_empty() || !value.trim().is_empty())
        && !value
            .chars()
            .any(|character| character.is_control() && character != '\n')
}

fn unique_ids<'a>(ids: impl Iterator<Item = &'a String> + Clone) -> bool {
    ids.clone()
        .enumerate()
        .all(|(index, id)| !ids.clone().skip(index + 1).any(|other| other == id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn milestone(id: &str) -> PlaybookMilestone {
        PlaybookMilestone {
            id: id.into(),
            title: "PR approved".into(),
            gate: PlaybookGateKind::Human,
            routine_id: "routine-pr".into(),
            retry_delay_seconds: 600,
            approver: Some("ferit".into()),
            deterministic_check: None,
            agent_report: PlaybookAgentReportPolicy::Signal,
            rewind: None,
            restart_on_new_pull_request: false,
            keep_watching: false,
            evaluator_models: None,
            team_agent_id: None,
            fixer_team_agent_id: None,
            fixer_job: None,
            active_hours: None,
            steward_delivery: PlaybookStewardDelivery::OnChange,
            on_enter: None,
            check_id: None,
            on_yes: Default::default(),
            on_no: Default::default(),
            on_yes_actions: Vec::new(),
            on_no_actions: Vec::new(),
            trials: Vec::new(),
        }
    }

    fn playbook() -> PlaybookConfiguration {
        PlaybookConfiguration {
            project_id: "project-1".into(),
            revision: 1,
            active_pipeline_name: "Ship to production".into(),
            milestones: vec![milestone("pr-approved")],
            saved_pipelines: Vec::new(),
            active_hours: None,
            updated_at_epoch_ms: 1,
            watches: Vec::new(),
            max_step_entries: None,
            change_path: None,
            independent_lines: None,
        }
    }

    fn passed(task: &str, milestone_id: &str) -> PlaybookStepProgress {
        PlaybookStepProgress {
            reviewed_head_oid: None,
            hand_decision: None,
            reading_only: false,
            task_id: task.into(),
            milestone_id: milestone_id.into(),
            routine_id: "routine-pr".into(),
            verdict: PlaybookStepVerdict::Passed,
            evidence: "Approval by ferit on the open PR.".into(),
            decided_at_epoch_ms: 10,
            next_attempt_at_epoch_ms: None,
            evaluator: PlaybookStepEvaluator::Routine,
            deterministic_fallback: None,
            rewind_count: 0,
            pull_request_number: None,
            due_at_epoch_ms: None,
            steward_request: None,
            steward_request_count: 0,
            on_enter_sent_at_epoch_ms: None,
            backoff_delay_ms: None,
            waiting_on: None,
            waiting_since_epoch_ms: None,
            answered_for: None,
            technical_error: None,
        }
    }

    #[test]
    fn a_project_keeps_the_pipelines_it_is_not_walking() {
        let kept = PlaybookPipeline {
            name: "Code review".into(),
            milestones: vec![milestone("pr-approved")],
        };
        let mut document = playbook();
        document.saved_pipelines = vec![kept.clone()];
        assert!(document.is_valid());
        // Every question counts, whichever pipeline holds it: a kept pipeline
        // naming a Routine that no longer exists would only break later.
        assert_eq!(document.all_milestones().count(), 2);

        // A pipeline is either the one in use or one of the kept ones. Two that
        // share a name could not be told apart on the board.
        let mut clashing = playbook();
        clashing.saved_pipelines = vec![PlaybookPipeline {
            name: clashing.active_pipeline_name.clone(),
            milestones: Vec::new(),
        }];
        assert!(!clashing.is_valid());

        let mut twice = playbook();
        twice.saved_pipelines = vec![kept.clone(), kept.clone()];
        assert!(!twice.is_valid());

        // A pipeline with no name cannot be switched to.
        let mut unnamed = playbook();
        unnamed.saved_pipelines = vec![PlaybookPipeline {
            name: "  ".into(),
            milestones: Vec::new(),
        }];
        assert!(!unnamed.is_valid());
        let mut anonymous_active = playbook();
        anonymous_active.active_pipeline_name = String::new();
        assert!(!anonymous_active.is_valid());

        // A kept pipeline's own questions are held to the same rules.
        let mut broken = playbook();
        broken.saved_pipelines = vec![PlaybookPipeline {
            name: "Code review".into(),
            milestones: vec![milestone("pr-approved"), milestone("pr-approved")],
        }];
        assert!(!broken.is_valid());

        let mut too_many = playbook();
        too_many.saved_pipelines = (0..=PLAYBOOK_SAVED_PIPELINES_MAX)
            .map(|index| PlaybookPipeline {
                name: format!("Pipeline {index}"),
                milestones: Vec::new(),
            })
            .collect();
        assert!(!too_many.is_valid());
    }

    #[test]
    fn a_task_stands_at_the_first_question_it_has_not_passed() {
        let mut document = playbook();
        document.milestones = vec![
            milestone("opened"),
            milestone("green"),
            milestone("shipped"),
        ];

        // No answers at all: the Task is at the very first question.
        assert_eq!(
            pipeline_position(&document.milestones, &[]),
            PlaybookPosition::At(0)
        );
        assert_eq!(
            pipeline_position(&document.milestones, &[&passed("task-1", "opened")]),
            PlaybookPosition::At(1)
        );

        // A later question answered out of order does not move the Task past
        // an earlier one it has not passed.
        assert_eq!(
            pipeline_position(&document.milestones, &[&passed("task-1", "shipped")]),
            PlaybookPosition::At(0)
        );

        let all = [
            passed("task-1", "opened"),
            passed("task-1", "green"),
            passed("task-1", "shipped"),
        ];
        assert_eq!(
            pipeline_position(&document.milestones, &all.iter().collect::<Vec<_>>()),
            PlaybookPosition::Done
        );

        // An answer recorded against a different Routine belongs to a question
        // this pipeline no longer asks, so it proves nothing here.
        let mut foreign = passed("task-1", "opened");
        foreign.routine_id = "routine-other".into();
        assert_eq!(
            pipeline_position(&document.milestones, &[&foreign]),
            PlaybookPosition::At(0)
        );
        assert!(!document.progress_matches_current_step(&foreign));
        assert!(document.progress_matches_current_step(&passed("task-1", "opened")));

        // A pipeline with no questions asks nothing of anyone.
        assert_eq!(pipeline_position(&[], &[]), PlaybookPosition::Done);
    }

    #[test]
    fn a_verdict_carries_a_retry_time_only_while_it_is_still_waiting() {
        let answer = passed("task-1", "pr-approved");
        assert!(answer.is_valid());

        let mut passed_with_retry = answer.clone();
        passed_with_retry.next_attempt_at_epoch_ms = Some(500);
        assert!(!passed_with_retry.is_valid());

        let mut waiting = answer.clone();
        waiting.verdict = PlaybookStepVerdict::Waiting;
        assert!(!waiting.is_valid());
        waiting.next_attempt_at_epoch_ms = Some(500);
        assert!(waiting.is_valid());

        let mut oversized = answer.clone();
        oversized.evidence = "x".repeat(PLAYBOOK_EVIDENCE_MAX_BYTES + 1);
        assert!(!oversized.is_valid());

        let mut anonymous = answer;
        anonymous.task_id = "  ".into();
        assert!(!anonymous.is_valid());
    }

    #[test]
    fn playbook_bounds_are_enforced() {
        assert!(playbook().is_valid());

        let mut oversized = playbook();
        oversized.milestones = (0..=PLAYBOOK_MILESTONES_MAX)
            .map(|index| milestone(&format!("milestone-{index}")))
            .collect();
        assert!(!oversized.is_valid());

        let mut zero_revision = playbook();
        zero_revision.revision = 0;
        assert!(!zero_revision.is_valid());
    }

    #[test]
    fn entry_ids_are_bounded_slugs_and_unique() {
        let mut duplicate = playbook();
        duplicate.milestones = vec![milestone("same"), milestone("same")];
        assert!(!duplicate.is_valid());

        let mut invalid_id = playbook();
        invalid_id.milestones[0].id = "no spaces allowed".into();
        assert!(!invalid_id.is_valid());

        let mut oversize_id = playbook();
        oversize_id.milestones[0].id = "x".repeat(PLAYBOOK_ENTRY_ID_MAX_BYTES + 1);
        assert!(!oversize_id.is_valid());
    }

    #[test]
    fn approver_is_human_gate_only() {
        let mut automatic_with_approver = playbook();
        automatic_with_approver.milestones[0].gate = PlaybookGateKind::Automatic;
        assert!(!automatic_with_approver.is_valid());

        let mut human_without_approver = playbook();
        human_without_approver.milestones[0].approver = None;
        assert!(!human_without_approver.is_valid());
    }

    fn automatic(check: Option<PlaybookDeterministicCheck>) -> PlaybookConfiguration {
        let mut document = playbook();
        document.milestones[0].gate = PlaybookGateKind::Automatic;
        document.milestones[0].approver = None;
        document.milestones[0].deterministic_check = check;
        document
    }

    #[test]
    fn only_an_automatic_step_restarts_on_a_new_pull_request() {
        let automatic = PlaybookMilestone {
            gate: PlaybookGateKind::Automatic,
            approver: None,
            restart_on_new_pull_request: true,
            ..milestone("pr-open")
        };
        assert!(automatic.is_valid());
        let human = PlaybookMilestone {
            gate: PlaybookGateKind::Human,
            approver: Some("Release manager".into()),
            ..automatic.clone()
        };
        assert!(!human.is_valid());
        assert!(
            PlaybookMilestone {
                restart_on_new_pull_request: false,
                keep_watching: false,
                ..human
            }
            .is_valid()
        );
    }

    fn hours(start: u16, end: u16) -> PlaybookActiveHours {
        PlaybookActiveHours {
            start_minute: start,
            end_minute: end,
            time_zone: "Europe/Berlin".into(),
            weekdays: None,
        }
    }

    #[test]
    fn active_hours_open_daily_and_may_span_midnight() {
        use PlaybookWeekday::{Friday, Monday, Saturday, Sunday, Thursday};
        let office = hours(9 * 60, 18 * 60);
        assert!(office.is_valid());
        assert!(office.contains(Sunday, 9 * 60));
        assert!(!office.contains(Monday, 18 * 60));
        assert_eq!(office.minutes_until_open(Monday, 12 * 60), 0);
        assert_eq!(office.minutes_until_open(Monday, 8 * 60 + 30), 30);
        assert_eq!(office.minutes_until_open(Monday, 18 * 60), 15 * 60);
        let night = hours(22 * 60, 6 * 60);
        assert!(
            night.contains(Monday, 23 * 60)
                && night.contains(Monday, 0)
                && night.contains(Monday, 5 * 60 + 59)
        );
        assert!(!night.contains(Monday, 6 * 60));
        assert_eq!(night.minutes_until_open(Monday, 21 * 60), 60);
        assert!(!hours(600, 600).is_valid());

        // Weekdays only: Friday evening waits for Monday morning.
        let weekdays = PlaybookActiveHours {
            weekdays: Some(PlaybookWeekday::ALL[..5].to_vec()),
            ..office.clone()
        };
        assert!(weekdays.is_valid());
        assert!(weekdays.contains(Friday, 10 * 60));
        assert!(!weekdays.contains(Saturday, 10 * 60));
        assert_eq!(
            weekdays.minutes_until_open(Friday, 18 * 60),
            2 * 1440 + 15 * 60
        );
        assert_eq!(weekdays.minutes_until_open(Sunday, 23 * 60), 10 * 60);
        // An overnight window opened on Friday runs into Saturday morning,
        // and one that would open on Saturday does not.
        let weeknights = PlaybookActiveHours {
            weekdays: Some(vec![Thursday, Friday]),
            ..night.clone()
        };
        assert!(weeknights.contains(Saturday, 5 * 60));
        assert!(!weeknights.contains(Sunday, 1));
        assert!(!weeknights.contains(Saturday, 23 * 60));
        assert_eq!(
            weeknights.minutes_until_open(Saturday, 6 * 60),
            5 * 1440 + 16 * 60
        );
        assert!(
            !PlaybookActiveHours {
                weekdays: Some(vec![]),
                ..office.clone()
            }
            .is_valid()
        );
        assert!(
            !PlaybookActiveHours {
                weekdays: Some(vec![Monday, Monday]),
                ..office.clone()
            }
            .is_valid()
        );
        assert!(!hours(0, MINUTES_PER_DAY).is_valid());
        assert!(
            !PlaybookActiveHours {
                time_zone: "Europe/Berlin ".into(),
                ..office.clone()
            }
            .is_valid()
        );

        // A step's own window replaces the Playbook's; otherwise it follows.
        let mut document = playbook();
        document.active_hours = Some(office.clone());
        assert!(document.is_valid());
        let step = document.milestones[0].clone();
        assert_eq!(document.active_hours_for(&step), Some(&office));
        let own = PlaybookMilestone {
            active_hours: Some(night.clone()),
            ..step
        };
        assert!(own.is_valid());
        assert_eq!(document.active_hours_for(&own), Some(&night));
        document.active_hours = Some(hours(1, 1));
        assert!(!document.is_valid());
    }

    #[test]
    fn a_step_overrides_its_evaluator_model_per_provider() {
        let with = |codex: Option<&str>, claude: Option<&str>| PlaybookMilestone {
            team_agent_id: None,
            fixer_team_agent_id: None,
            fixer_job: None,
            evaluator_models: Some(PlaybookStepEvaluatorModels {
                codex_model: codex.map(str::to_owned),
                claude_model: claude.map(str::to_owned),
            }),
            ..milestone("pr-approved")
        };
        let step = with(Some("gpt-5.6-luna"), None);
        assert!(step.is_valid());
        let models = step.evaluator_models.as_ref().unwrap();
        assert_eq!(models.model_for("codex"), Some("gpt-5.6-luna"));
        assert_eq!(models.model_for("claude"), None);
        assert_eq!(models.model_for("gemini"), None);
        // Human gates are evaluated too, so they may choose their model.
        assert!(with(None, Some("haiku")).is_valid());
        // Following the Project for every provider is stored as `None`.
        assert!(!with(None, None).is_valid());
        assert!(!with(Some(" "), None).is_valid());
        assert!(
            !with(
                Some(&"m".repeat(PLAYBOOK_EVALUATOR_MODEL_MAX_BYTES + 1)),
                None
            )
            .is_valid()
        );
        assert!(!with(None, Some("opus\n")).is_valid());
    }

    #[test]
    fn a_step_sends_its_task_back_only_to_an_earlier_step_of_its_own_pipeline() {
        let automatic = |id: &str| PlaybookMilestone {
            gate: PlaybookGateKind::Automatic,
            approver: None,
            ..milestone(id)
        };
        let rewind = |to: &str| {
            Some(PlaybookStepRewind {
                to_milestone_id: to.into(),
                when: "A new development PR from the Task branch is open.".into(),
                max_times: 2,
            })
        };
        let mut document = playbook();
        document.milestones = vec![
            automatic("pr-open"),
            automatic("merged"),
            PlaybookMilestone {
                rewind: rewind("pr-open"),
                ..automatic("deployed")
            },
        ];
        assert!(document.is_valid());

        // Forward, self, and unknown targets would loop or point nowhere.
        for target in ["deployed", "done", "missing"] {
            let mut invalid = document.clone();
            invalid.milestones[2].rewind = rewind(target);
            assert!(!invalid.is_valid(), "{target}");
        }
        let mut forward = document.clone();
        forward.milestones[2].rewind = None;
        forward.milestones[0].rewind = rewind("merged");
        assert!(!forward.is_valid());

        // A kept pipeline is held to the same rule.
        let mut kept = playbook();
        kept.saved_pipelines = vec![PlaybookPipeline {
            name: "Hotfix".into(),
            milestones: vec![PlaybookMilestone {
                rewind: rewind("merged"),
                ..automatic("pr-open")
            }],
        }];
        assert!(!kept.is_valid());

        // Bounds: at least one and at most the cap, a nonblank condition, and
        // never on a human gate.
        for max_times in [0, PLAYBOOK_REWIND_MAX_TIMES + 1] {
            let mut invalid = document.clone();
            invalid.milestones[2].rewind.as_mut().unwrap().max_times = max_times;
            assert!(!invalid.is_valid());
        }
        let mut blank = document.clone();
        blank.milestones[2].rewind.as_mut().unwrap().when = "  ".into();
        assert!(!blank.is_valid());
        let mut long = document.clone();
        long.milestones[2].rewind.as_mut().unwrap().when =
            "x".repeat(PLAYBOOK_REWIND_WHEN_MAX_BYTES + 1);
        assert!(!long.is_valid());
        let mut human = document.clone();
        human.milestones[2].gate = PlaybookGateKind::Human;
        human.milestones[2].approver = Some("ferit".into());
        assert!(!human.is_valid());
    }

    #[test]
    fn deterministic_checks_are_automatic_only_and_bound_their_base_branch() {
        let check = |base: Option<&str>| PlaybookDeterministicCheck {
            kind: PlaybookDeterministicCheckKind::PullRequestMerged,
            base_branch: base.map(str::to_owned),
        };
        assert!(automatic(None).is_valid());
        assert!(automatic(Some(check(None))).is_valid());
        assert!(automatic(Some(check(Some("release/2026.10")))).is_valid());
        let longest = "b".repeat(PLAYBOOK_BASE_BRANCH_MAX_BYTES);
        assert!(automatic(Some(check(Some(&longest)))).is_valid());

        for invalid in ["", " ", "has space", "tab\there", &"b".repeat(256)] {
            assert!(
                !automatic(Some(check(Some(invalid)))).is_valid(),
                "{invalid:?} must be rejected"
            );
        }

        let committed = |base: Option<&str>| PlaybookDeterministicCheck {
            kind: PlaybookDeterministicCheckKind::BranchCommitted,
            base_branch: base.map(str::to_owned),
        };
        assert!(automatic(Some(committed(None))).is_valid());
        assert!(!automatic(Some(committed(Some("development")))).is_valid());

        let reached = |base: Option<&str>| PlaybookDeterministicCheck {
            kind: PlaybookDeterministicCheckKind::ChangeReachedBranch,
            base_branch: base.map(str::to_owned),
        };
        assert!(automatic(Some(reached(Some("master")))).is_valid());
        assert!(!automatic(Some(reached(None))).is_valid());
        assert!(!automatic(Some(reached(Some("has space")))).is_valid());

        // A pull-request read cannot prove a named person's approval.
        let mut human = playbook();
        human.milestones[0].deterministic_check = Some(check(None));
        assert!(!human.is_valid());

        // Kept pipelines are held to the same rule.
        let mut kept = automatic(None);
        kept.saved_pipelines = vec![PlaybookPipeline {
            name: "Kept".into(),
            milestones: human.milestones.clone(),
        }];
        assert!(!kept.is_valid());
    }

    #[test]
    fn only_a_routine_answer_explains_a_deterministic_fallback() {
        let mut routine = passed("task-1", "pr-approved");
        routine.deterministic_fallback = Some(PlaybookDeterministicFallback::MultipleMatches);
        assert!(routine.is_valid());

        let mut deterministic = routine.clone();
        deterministic.evaluator = PlaybookStepEvaluator::Deterministic;
        assert!(!deterministic.is_valid());
        deterministic.deterministic_fallback = None;
        assert!(deterministic.is_valid());
    }

    #[test]
    fn an_agent_report_can_pass_only_an_automatic_step() {
        // Documents written before agent reports treat a report as a signal.
        assert_eq!(
            PlaybookAgentReportPolicy::default(),
            PlaybookAgentReportPolicy::Signal
        );

        for policy in [
            PlaybookAgentReportPolicy::Off,
            PlaybookAgentReportPolicy::Signal,
            PlaybookAgentReportPolicy::Trusted,
        ] {
            let mut document = automatic(None);
            document.milestones[0].agent_report = policy;
            assert!(document.is_valid(), "{policy:?} on an automatic step");
        }

        // An Agent cannot approve on behalf of a named person.
        let mut human = playbook();
        human.milestones[0].agent_report = PlaybookAgentReportPolicy::Signal;
        assert!(human.is_valid());
        human.milestones[0].agent_report = PlaybookAgentReportPolicy::Trusted;
        assert!(!human.is_valid());

        let mut agent = passed("task-1", "pr-approved");
        agent.evaluator = PlaybookStepEvaluator::Agent;
        assert!(agent.is_valid());
        agent.deterministic_fallback = Some(PlaybookDeterministicFallback::Timeout);
        assert!(!agent.is_valid());
    }
}
