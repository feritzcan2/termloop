//! What the commands of one agent run did, as the daemon that ran them saw it.

use serde::{Deserialize, Serialize};

/// Counts only commands that ended by themselves or at their time limit: not
/// a refused one, the setup commands, or one that lost its container.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookRunCommands {
    pub ran: u32,
    /// Those that exited with another code than zero, or were timed out.
    pub failed: u32,
    /// How the last one ended. `None` when it was timed out or none ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_exit_code: Option<i32>,
}

impl PlaybookRunCommands {
    /// `exit_code` is `None` for a command stopped at its time limit.
    pub fn record(&mut self, exit_code: Option<i32>) {
        self.ran = self.ran.saturating_add(1);
        if exit_code != Some(0) {
            self.failed = self.failed.saturating_add(1);
        }
        self.last_exit_code = exit_code;
    }

    pub fn is_valid(&self) -> bool {
        self.failed <= self.ran
            && match self.last_exit_code {
                Some(0) => self.failed < self.ran,
                Some(_) => self.failed > 0,
                None => self.ran == 0 || self.failed > 0,
            }
    }

    /// For example "ran 3 commands, 1 did not exit with 0, last exit 0". Not
    /// "failed": `grep` and `diff` answer with 1, and nobody may read that as
    /// a failed test.
    pub fn phrase(&self) -> String {
        let count = match self.ran {
            0 => return "ran no commands".into(),
            1 => "ran 1 command".to_owned(),
            ran => format!("ran {ran} commands"),
        };
        let failed = match self.failed {
            0 => String::new(),
            failed => format!(", {failed} did not exit with 0"),
        };
        let last = match self.last_exit_code {
            Some(code) => format!("last exit {code}"),
            None => "last timed out".into(),
        };
        format!("{count}{failed}, {last}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phrase_and_the_counts_follow_what_each_command_did() {
        let mut commands = PlaybookRunCommands::default();
        assert!(commands.is_valid());
        assert_eq!(commands.phrase(), "ran no commands");
        for (exit_code, phrase) in [
            (Some(0), "ran 1 command, last exit 0"),
            (
                Some(101),
                "ran 2 commands, 1 did not exit with 0, last exit 101",
            ),
            (
                None,
                "ran 3 commands, 2 did not exit with 0, last timed out",
            ),
            (
                Some(0),
                "ran 4 commands, 2 did not exit with 0, last exit 0",
            ),
        ] {
            commands.record(exit_code);
            assert!(commands.is_valid());
            assert_eq!(commands.phrase(), phrase);
        }
    }

    #[test]
    fn counts_that_contradict_each_other_are_invalid() {
        for (ran, failed, last_exit_code) in [
            (1, 2, Some(1)),
            (0, 0, Some(0)),
            (1, 1, Some(0)),
            (1, 0, Some(1)),
            (1, 0, None),
        ] {
            let commands = PlaybookRunCommands {
                ran,
                failed,
                last_exit_code,
            };
            assert!(!commands.is_valid(), "{commands:?}");
        }
    }
}
