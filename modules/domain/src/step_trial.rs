//! The first run of a step's agent is its trial, and what it taught is kept
//! on the step: its "way", the shortest commands that worked and what an
//! agent has to know beforehand. Every later run is told it.
//!
//! A trial is an ordinary run; nothing here changes what the step asks, what
//! counts as yes, or what its agent may do.

use serde::{Deserialize, Serialize};

use crate::{
    PlaybookRunCommands, PlaybookStepAction, PlaybookStepActionKind, PlaybookStepAnswer,
    is_unsafe_display_character,
};

pub const STEP_WAY_COMMANDS_MAX: usize = 8;
pub const STEP_WAY_LINES_MAX: usize = 6;
pub const STEP_WAY_LINE_MAX_BYTES: usize = 240;
pub const STEP_LEFT_OUT_TESTS_MAX: u32 = 100_000;
/// After this long the helper proves again what is left out.
pub const STEP_LEFT_OUT_RENEWED_AFTER_MS: u64 = 3 * 24 * 60 * 60 * 1_000;
/// After this long nothing is left out any more that was not proved again.
pub const STEP_LEFT_OUT_HOLDS_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
/// One sentence for people, such as what is missing.
pub const STEP_TRIAL_TEXT_MAX_BYTES: usize = 600;
/// How often the server runs a step again for one change to finish its trial.
pub const STEP_TRIAL_REPEATS_MAX: usize = 2;
/// Technical ends in a row after which a step gets its helper once more.
pub const STEP_TECHNICAL_ENDS_MAX: usize = 2;

/// Which of the step's agents: with `None`, the one that answers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookStepTrialAction {
    pub answer: PlaybookStepAnswer,
    pub kind: PlaybookStepActionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookStepWayCommand {
    pub command: String,
    /// It downloads, so it runs with the proxy's variables.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub downloads: bool,
    /// It installs programs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub as_root: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepLeftOutReason {
    /// Nobody can answer them in the Project's environment.
    CannotRunHere,
    /// They fail on the tracked branch as well.
    FailsAlready,
}

/// Tests that later runs leave out from the start, and say so. The server saw
/// them fail on the tracked branch, and the way's commands work without them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookStepLeftOut {
    /// Their names, or that of their group.
    pub tests: String,
    pub count: u32,
    pub reason: StepLeftOutReason,
    /// In one short sentence.
    pub why: String,
    /// The text in the way's commands that leaves them out.
    pub filter: String,
    /// Runs only them, and does not end with 0 while the reason stands.
    pub shown_by: String,
}

impl PlaybookStepLeftOut {
    /// Whether this command ran without them.
    pub fn is_left_out_by(&self, command: &str) -> bool {
        command.contains(&self.filter)
    }

    fn problem(&self, commands: &[PlaybookStepWayCommand]) -> Option<String> {
        let texts = [&self.tests, &self.why, &self.filter];
        if !texts
            .into_iter()
            .all(|text| crate::valid_environment_text(text, STEP_WAY_LINE_MAX_BYTES))
        {
            return Some(format!(
                "leftOut: tests, why, and filter are one line of 1 to {STEP_WAY_LINE_MAX_BYTES} bytes each"
            ));
        }
        if self.count == 0 || self.count > STEP_LEFT_OUT_TESTS_MAX {
            return Some("leftOut: count is the number of tests".into());
        }
        if let Some(problem) = command_problem("leftOut.shownBy", &self.shown_by) {
            return Some(problem);
        }
        if self.is_left_out_by(&self.shown_by) {
            return Some("leftOut: shownBy runs only what is left out, so without filter".into());
        }
        (!commands
            .iter()
            .any(|command| self.is_left_out_by(&command.command)))
        .then(|| "leftOut: filter has to stand in one of the commands, word for word".into())
    }
}

fn command_problem(name: &str, command: &String) -> Option<String> {
    crate::run_environment::commands_problem(name, std::slice::from_ref(command)).or_else(|| {
        command
            .chars()
            .any(is_unsafe_display_character)
            .then(|| format!("{name}: plain characters only"))
    })
}

/// How a step is best done. Its commands were run by the server or accepted
/// by an admin; its lines are words of an agent or an admin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookStepWay {
    /// In order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<PlaybookStepWayCommand>,
    /// Tools and settings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<PlaybookStepLeftOut>,
    /// The commit of the tracked branch the server saw that at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at_epoch_ms: Option<u64>,
    /// Stands for the environment it was seen in: another one may answer what
    /// that one could not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_in: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hints: Vec<String>,
}

impl PlaybookStepWay {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// What is wrong with it, for whoever wrote it.
    pub fn problem(&self) -> Option<String> {
        if self.commands.len() > STEP_WAY_COMMANDS_MAX {
            return Some(format!("commands: at most {STEP_WAY_COMMANDS_MAX}"));
        }
        for command in &self.commands {
            if let Some(problem) = command_problem("commands", &command.command) {
                return Some(problem);
            }
        }
        if self.left_out.len() > STEP_WAY_LINES_MAX {
            return Some(format!("leftOut: at most {STEP_WAY_LINES_MAX}"));
        }
        let problem = |left_out: &PlaybookStepLeftOut| left_out.problem(&self.commands);
        if let Some(problem) = self.left_out.iter().find_map(problem) {
            return Some(problem);
        }
        for (name, lines) in [("needs", &self.needs), ("hints", &self.hints)] {
            if lines.len() > STEP_WAY_LINES_MAX
                || !lines
                    .iter()
                    .all(|line| crate::valid_environment_text(line, STEP_WAY_LINE_MAX_BYTES))
            {
                return Some(format!(
                    "{name}: at most {STEP_WAY_LINES_MAX} lines of 1 to {STEP_WAY_LINE_MAX_BYTES} bytes"
                ));
            }
        }
        None
    }

    /// Whether what is left out has to be proved again.
    pub fn is_to_be_seen_again(&self, environment: &str, now: u64) -> bool {
        !self.left_out.is_empty()
            && !self.was_seen_within(STEP_LEFT_OUT_RENEWED_AFTER_MS, environment, now)
    }

    /// Whether runs may still leave out what it leaves out.
    pub fn holds(&self, environment: &str, now: u64) -> bool {
        self.left_out.is_empty() || self.was_seen_within(STEP_LEFT_OUT_HOLDS_MS, environment, now)
    }

    fn was_seen_within(&self, max_ms: u64, environment: &str, now: u64) -> bool {
        self.seen_in.as_deref() == Some(environment)
            && self
                .seen_at_epoch_ms
                .is_some_and(|at| now.saturating_sub(at) <= max_ms)
    }

    /// The same with every test back in: no command leaves one out.
    pub fn with_all_tests(mut self) -> Self {
        let left_out = std::mem::take(&mut self.left_out);
        self.commands.retain(|command| {
            !left_out
                .iter()
                .any(|left_out| left_out.is_left_out_by(&command.command))
        });
        Self {
            seen_at_commit: None,
            seen_at_epoch_ms: None,
            seen_in: None,
            ..self
        }
    }

    /// What `before` left out by name and this one still does without a word.
    pub fn leaves_out_in_silence(&self, before: &Self) -> Option<String> {
        before
            .left_out
            .iter()
            .filter(|known| {
                !self
                    .left_out
                    .iter()
                    .any(|left_out| left_out.filter == known.filter)
            })
            .find(|known| {
                self.commands
                    .iter()
                    .any(|command| known.is_left_out_by(&command.command))
            })
            .map(|known| {
                format!(
                    "leftOut: \"{}\" is no longer named, but a command still leaves it out",
                    known.tests
                )
            })
    }

    /// Every text of it.
    pub fn texts(&self) -> impl Iterator<Item = &String> {
        self.commands
            .iter()
            .map(|command| &command.command)
            .chain(&self.needs)
            .chain(&self.hints)
            .chain(self.left_out.iter().flat_map(|left_out| {
                [
                    &left_out.tests,
                    &left_out.why,
                    &left_out.filter,
                    &left_out.shown_by,
                ]
            }))
    }
}

/// What the server measured of the last run that answered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookStepUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookStepTrialState {
    /// The next run is the trial.
    #[default]
    Open,
    /// A person turned it off.
    Off,
    /// The run is at work, or runs again.
    Running,
    /// Its run is over and the helper works on the way, or waits for that.
    Helping,
    Done,
    /// It could not be brought to an end; `missing` says why.
    Failed,
}

/// The trial of one of a step's agents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookStepTrial {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<PlaybookStepTrialAction>,
    /// Of what the agent is asked and which agent it is. Another one opens
    /// the trial again.
    pub asked_for: String,
    pub state: PlaybookStepTrialState,
    /// Runs that began before say nothing about this trial, and once it is
    /// settled, only what ended later counts.
    pub since_epoch_ms: u64,
    /// A person started it for a chosen change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_hand: bool,
    /// The change does not stand at the step, so that what its run says is
    /// only shown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_shown: bool,
    /// It was turned off when a person started it, and is again afterwards.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stays_off: bool,
    /// The runs of this trial, its repeats included, the oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<String>,
    /// The change they were for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// The last of them ended for a technical reason.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub technical: bool,
    /// The step is to run again for the same change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repeats: bool,
    /// Helpers that began for the last run and did not come to an end.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub begun: u32,
    /// The helper asked for another setup of the Project's environment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked_for_setup: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<String>,
    /// What only a person can change, in the helper's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub way: Option<PlaybookStepWay>,
    #[serde(default, skip_serializing_if = "PlaybookStepUsage::is_unknown")]
    pub usage: PlaybookStepUsage,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

impl PlaybookStepUsage {
    fn is_unknown(&self) -> bool {
        *self == Self::default()
    }
}

impl PlaybookStepTrial {
    pub fn open(action: Option<PlaybookStepTrialAction>, asked_for: String, now: u64) -> Self {
        Self {
            action,
            asked_for,
            state: PlaybookStepTrialState::Open,
            since_epoch_ms: now,
            by_hand: false,
            only_shown: false,
            stays_off: false,
            runs: Vec::new(),
            task_id: None,
            technical: false,
            repeats: false,
            begun: 0,
            asked_for_setup: false,
            missing: None,
            proposal: None,
            way: None,
            usage: PlaybookStepUsage::default(),
        }
    }

    /// A run of it is at work, or its helper.
    pub fn is_at_work(&self) -> bool {
        matches!(
            self.state,
            PlaybookStepTrialState::Running | PlaybookStepTrialState::Helping
        )
    }

    /// Ends it as `state`, or turned off where it was before a person started
    /// it. From here on it is watched like any other.
    pub fn settle(&mut self, state: PlaybookStepTrialState) {
        self.state = if self.stays_off {
            PlaybookStepTrialState::Off
        } else {
            state
        };
        self.by_hand = false;
        self.only_shown = false;
        self.stays_off = false;
    }

    pub fn may_repeat(&self) -> bool {
        self.runs.len() <= STEP_TRIAL_REPEATS_MAX
    }

    /// Whether this run is the trial's.
    pub fn has_run(&self, run_id: &str) -> bool {
        self.runs.iter().any(|id| id == run_id)
    }

    /// Whether nothing is left to be done for it.
    pub fn is_settled(&self) -> bool {
        matches!(
            self.state,
            PlaybookStepTrialState::Done | PlaybookStepTrialState::Failed
        )
    }

    pub fn is_valid(&self) -> bool {
        let id = |id: &str| crate::valid_environment_text(id, 256);
        let sentence = |text: &Option<String>| {
            text.as_deref()
                .is_none_or(|text| crate::valid_environment_text(text, STEP_TRIAL_TEXT_MAX_BYTES))
        };
        crate::valid_environment_text(&self.asked_for, 128)
            && self
                .action
                .is_none_or(|action| action.kind != PlaybookStepActionKind::Comment)
            && self.runs.len() <= STEP_TRIAL_REPEATS_MAX + 1
            && self.runs.iter().all(|run| id(run))
            && self.task_id.as_deref().is_none_or(id)
            && sentence(&self.missing)
            && sentence(&self.proposal)
            && self.way.as_ref().is_none_or(|way| {
                way.problem().is_none()
                    && way
                        .seen_at_commit
                        .as_deref()
                        .is_none_or(crate::valid_commit_oid)
                    && way.seen_in.as_deref().is_none_or(id)
                    && (way.left_out.is_empty()
                        || (way.seen_at_commit.is_some()
                            && way.seen_at_epoch_ms.is_some()
                            && way.seen_in.is_some()))
            })
    }
}

/// Which actions of a step an agent does, the fixer's work left out.
pub fn step_trial_action(
    answer: PlaybookStepAnswer,
    action: &PlaybookStepAction,
) -> Option<PlaybookStepTrialAction> {
    match action {
        PlaybookStepAction::Comment { .. } => None,
        PlaybookStepAction::Agent(_) | PlaybookStepAction::PullRequest(_) => {
            Some(PlaybookStepTrialAction {
                answer,
                kind: action.kind(),
            })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepHelpState {
    Running,
    /// It saved a way, or asked the Project's setup for what was missing.
    Succeeded,
    Failed,
    /// The server stopped meanwhile.
    Interrupted,
}

/// One run of the agent that finds out how a step is best done. A Project
/// has one at a time; the newest is kept in the state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StepHelpRecord {
    pub id: String,
    pub project_id: String,
    pub milestone_id: String,
    pub milestone_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<PlaybookStepTrialAction>,
    /// The run it learns from.
    pub run_id: String,
    pub started_at_epoch_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_epoch_ms: Option<u64>,
    pub state: StepHelpState,
    /// What came of it, in one sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<PlaybookRunCommands>,
}

impl StepHelpRecord {
    pub fn is_valid(&self) -> bool {
        [&self.id, &self.project_id, &self.milestone_id, &self.run_id]
            .into_iter()
            .all(|id| crate::valid_environment_text(id, 256))
            && !self.milestone_title.trim().is_empty()
            && self.finished_at_epoch_ms.is_some() == (self.state != StepHelpState::Running)
            && self.detail.as_deref().is_none_or(|detail| {
                crate::valid_environment_text(detail, STEP_TRIAL_TEXT_MAX_BYTES)
            })
            && self
                .commands
                .as_ref()
                .is_none_or(PlaybookRunCommands::is_valid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_way_is_bounded_plain_text() {
        let line = |text: &str| PlaybookStepWay {
            hints: vec![text.into()],
            ..PlaybookStepWay::default()
        };
        assert_eq!(line("The unit tests need no database.").problem(), None);
        for wrong in ["", "two\nlines", &"x".repeat(STEP_WAY_LINE_MAX_BYTES + 1)] {
            assert!(line(wrong).problem().unwrap().starts_with("hints: "));
        }
        let command = |command: &str| PlaybookStepWay {
            commands: vec![PlaybookStepWayCommand {
                command: command.into(),
                downloads: false,
                as_root: false,
            }],
            ..PlaybookStepWay::default()
        };
        assert_eq!(command("npm test").problem(), None);
        assert!(command("npm\ntest").problem().is_some());
        let many = PlaybookStepWay {
            commands: vec![command("npm test").commands[0].clone(); STEP_WAY_COMMANDS_MAX + 1],
            ..PlaybookStepWay::default()
        };
        assert!(many.problem().is_some());
    }

    #[test]
    fn what_is_left_out_is_named_and_left_out_by_the_commands() {
        let left_out = PlaybookStepLeftOut {
            tests: "The tests of the storage client".into(),
            count: 7,
            reason: StepLeftOutReason::CannotRunHere,
            why: "They need a sign-in to a cloud service.".into(),
            filter: "--filter Category!=Cloud".into(),
            shown_by: "dotnet test --filter Category=Cloud".into(),
        };
        let way = |left_out: PlaybookStepLeftOut| PlaybookStepWay {
            commands: vec![PlaybookStepWayCommand {
                command: "dotnet test --filter Category!=Cloud".into(),
                downloads: false,
                as_root: false,
            }],
            left_out: vec![left_out],
            ..PlaybookStepWay::default()
        };
        assert_eq!(way(left_out.clone()).problem(), None);
        let changed = |change: &dyn Fn(&mut PlaybookStepLeftOut)| {
            let mut left_out = left_out.clone();
            change(&mut left_out);
            way(left_out).problem()
        };
        assert!(changed(&|value| value.tests.clear()).is_some());
        assert!(changed(&|value| value.count = 0).is_some());
        assert!(changed(&|value| value.filter = "--filter Other".into()).is_some());
        assert!(changed(&|value| value.shown_by = "a\nb".into()).is_some());
        assert!(changed(&|value| value.shown_by.push_str(" --filter Category!=Cloud")).is_some());

        // Nothing is left out that the server did not see fail somewhere.
        let mut trial = PlaybookStepTrial::open(None, "a".into(), 1);
        trial.way = Some(way(left_out.clone()));
        assert!(!trial.is_valid());
        let known = trial.way.as_mut().unwrap();
        known.seen_at_commit = Some("a".repeat(40));
        known.seen_at_epoch_ms = Some(1_000);
        known.seen_in = Some("one".into());
        assert!(trial.is_valid());

        // It gets old, and another environment may answer it.
        let known = trial.way.unwrap();
        let later = 1_000 + STEP_LEFT_OUT_RENEWED_AFTER_MS + 1;
        assert!(!known.is_to_be_seen_again("one", 2_000));
        assert!(known.is_to_be_seen_again("one", later) && known.holds("one", later));
        assert!(!known.holds("one", 1_001 + STEP_LEFT_OUT_HOLDS_MS));
        assert!(known.is_to_be_seen_again("two", 2_000) && !known.holds("two", 2_000));
        let silent = PlaybookStepWay {
            left_out: vec![],
            ..known.clone()
        };
        assert!(silent.leaves_out_in_silence(&known).is_some());
        assert!(known.leaves_out_in_silence(&known).is_none());
        let all = known.with_all_tests();
        assert!(all.is_empty(), "{all:?}");
    }

    #[test]
    fn a_trial_is_repeated_twice_at_most() {
        let mut trial = PlaybookStepTrial::open(None, "a".into(), 1);
        for run in ["one", "two", "three"] {
            assert!(trial.may_repeat());
            trial.runs.push(run.into());
        }
        assert!(!trial.may_repeat());
        assert!(trial.is_valid());
    }
}
