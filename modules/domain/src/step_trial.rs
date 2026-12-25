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
    /// What fails on the tracked branch already.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub known_failures: Vec<String>,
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
            let command = std::slice::from_ref(&command.command);
            if let Some(problem) = crate::run_environment::commands_problem("commands", command) {
                return Some(problem);
            }
            if command[0].chars().any(is_unsafe_display_character) {
                return Some("commands: plain characters only".into());
            }
        }
        for (name, lines) in [
            ("needs", &self.needs),
            ("knownFailures", &self.known_failures),
            ("hints", &self.hints),
        ] {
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

    /// Every text of it.
    pub fn texts(&self) -> impl Iterator<Item = &String> {
        self.commands
            .iter()
            .map(|command| &command.command)
            .chain(&self.needs)
            .chain(&self.known_failures)
            .chain(&self.hints)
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
            && self.way.as_ref().is_none_or(|way| way.problem().is_none())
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
