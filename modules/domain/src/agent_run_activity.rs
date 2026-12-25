//! What an agent said and did in one run, as the server saw it: for a person
//! who looks at it while it works or soon after. Nothing is decided from it.

use serde::{Deserialize, Serialize};

pub const AGENT_RUN_ACTIVITY_ENTRIES_MAX: usize = 200;
/// Of all texts of one run together.
pub const AGENT_RUN_ACTIVITY_MAX_BYTES: usize = 256 * 1_024;
pub const AGENT_RUN_ACTIVITY_TEXT_MAX_BYTES: usize = 4 * 1_024;
/// Runs of one Project whose activity is kept after their end, the newest.
pub const AGENT_RUN_ACTIVITIES_MAX: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentRunActivityKind {
    /// It wrote something.
    Said,
    /// It ran a command in its container.
    Command,
    /// It handed over how a Project is built, which the server then repeats.
    Submission,
    /// It used a tool, whose name is the text.
    Tool,
}

/// One field of what a tool was given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunToolInput {
    pub name: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubmissionAnswer {
    Accepted,
    Refused,
    Noted,
}

/// Its texts are untrusted, and hold nothing that looks secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunActivityEntry {
    pub kind: AgentRunActivityKind,
    pub at_epoch_ms: u64,
    /// `None` while it is under way, and for what was said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_epoch_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub withheld: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<SubmissionAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Whose tool it is; `None` for one of the agent program itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<AgentRunToolInput>,
    /// There were more inputs than are kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inputs_cut: bool,
    /// How often the tool was used in a row, when more than once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// How many of these uses failed, when any did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<u32>,
}

impl AgentRunActivityEntry {
    pub fn new(kind: AgentRunActivityKind, at_epoch_ms: u64) -> Self {
        Self {
            kind,
            at_epoch_ms,
            finished_at_epoch_ms: None,
            text: None,
            output: None,
            withheld: false,
            exit_code: None,
            timed_out: false,
            answer: None,
            reason: None,
            server: None,
            inputs: Vec::new(),
            inputs_cut: false,
            count: None,
            failed: None,
        }
    }

    pub fn is_under_way(&self) -> bool {
        self.kind != AgentRunActivityKind::Said && self.finished_at_epoch_ms.is_none()
    }

    pub fn bytes(&self) -> usize {
        let inputs = self
            .inputs
            .iter()
            .flat_map(|input| [&input.name, &input.text]);
        [&self.text, &self.output, &self.reason, &self.server]
            .into_iter()
            .flatten()
            .chain(inputs)
            .map(String::len)
            .sum()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunActivity {
    /// Oldest first.
    pub entries: Vec<AgentRunActivityEntry>,
    pub left_out: u32,
}

impl AgentRunActivity {
    /// Puts `entry` where its time belongs: what an agent said is known a
    /// little later than what it did.
    pub fn add(&mut self, entry: AgentRunActivityEntry) {
        let at = self
            .entries
            .partition_point(|known| known.at_epoch_ms <= entry.at_epoch_ms);
        self.entries.insert(at, entry);
        self.trim();
    }

    /// Leaves out the oldest of what is more than is kept, but nothing that
    /// is under way.
    pub fn trim(&mut self) {
        let mut bytes = self
            .entries
            .iter()
            .map(AgentRunActivityEntry::bytes)
            .sum::<usize>();
        while self.entries.len() > AGENT_RUN_ACTIVITY_ENTRIES_MAX
            || bytes > AGENT_RUN_ACTIVITY_MAX_BYTES
        {
            let Some(oldest) = self.entries.iter().position(|entry| !entry.is_under_way()) else {
                return;
            };
            bytes -= self.entries.remove(oldest).bytes();
            self.left_out = self.left_out.saturating_add(1);
        }
    }

    pub fn last_at_epoch_ms(&self) -> u64 {
        self.entries.last().map_or(0, |entry| entry.at_epoch_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_stays_in_order_and_within_its_bounds() {
        let entry = |at: u64, text: &str| AgentRunActivityEntry {
            text: Some(text.into()),
            ..AgentRunActivityEntry::new(AgentRunActivityKind::Said, at)
        };
        let mut activity = AgentRunActivity::default();
        activity.add(AgentRunActivityEntry::new(AgentRunActivityKind::Command, 0));
        activity.add(entry(9, "later"));
        activity.add(entry(5, "earlier"));
        let order = activity.entries.iter().map(|entry| entry.at_epoch_ms);
        assert_eq!(order.collect::<Vec<_>>(), [0, 5, 9]);
        for at in 10..400 {
            activity.add(entry(at, "x"));
        }
        assert_eq!(activity.entries.len(), AGENT_RUN_ACTIVITY_ENTRIES_MAX);
        assert_eq!(activity.left_out, 393 - 200);
        assert!(activity.entries[0].is_under_way());
        for at in 400..500 {
            activity.add(entry(at, &"x".repeat(AGENT_RUN_ACTIVITY_TEXT_MAX_BYTES)));
        }
        let bytes = activity.entries.iter().map(AgentRunActivityEntry::bytes);
        assert!(bytes.sum::<usize>() <= AGENT_RUN_ACTIVITY_MAX_BYTES);
    }
}
