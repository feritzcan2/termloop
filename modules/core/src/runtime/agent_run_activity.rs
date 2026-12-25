//! What the agents at work say and do right now, for people who look at them.
//! In memory: only what is over goes to the history. Nothing is decided from
//! it, and none of it holds what looks secret.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use termloop_domain::{
    AGENT_RUN_ACTIVITY_TEXT_MAX_BYTES, AgentRunActivity, AgentRunActivityEntry,
    AgentRunActivityKind, AgentRunKind, PlaybookRunCommands, SubmissionAnswer, may_not_be_public,
};

use crate::companion_integrations::steward::bounded_excerpt;
use crate::runtime::playbook_evaluation::run_output::{clean_text, without_secrets};
use crate::signed_in_accounts::PrivateAddresses;

pub(crate) mod watch;

const COMMAND_MAX_BYTES: usize = 1_024;
const REASON_MAX_BYTES: usize = 1_000;
/// A journal that belongs to no run for this long is dropped.
const UNUSED_MS: u64 = 60 * 1_000;

#[derive(Default)]
struct Journal {
    over: AgentRunActivity,
    /// By the number each was given.
    under_way: Vec<(u64, AgentRunActivityEntry)>,
    commands: PlaybookRunCommands,
    /// What the list of runs has it as, once the watch saw it.
    listed_as: Option<(AgentRunKind, String)>,
    changed_at_epoch_ms: u64,
}

#[derive(Default)]
struct Journals {
    /// By the run that a container is made for.
    runs: HashMap<String, Journal>,
    changes: u64,
    private: Arc<PrivateAddresses>,
}

/// Shared by the tools of the agents, the container engine, and the core.
#[derive(Clone, Default)]
pub(crate) struct RunJournals(Arc<Mutex<Journals>>);

/// How a command ended, or none that lost its container.
pub(crate) struct EndedCommand<'a> {
    pub(crate) exit_code: Option<i32>,
    pub(crate) output: &'a str,
}

impl RunJournals {
    fn lock(&self) -> MutexGuard<'_, Journals> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// From here on nobody reads these addresses in what the agents say and
    /// do. Until then a line with any address is left out as a whole.
    pub(crate) fn hide(&self, private: PrivateAddresses) {
        self.lock().private = Arc::new(private);
    }

    /// `text` for people to read.
    fn readable(&self, text: &str) -> String {
        let private = self.lock().private.clone();
        private.left_out_of(&clean_text(text)).into_owned()
    }

    fn change<T>(&self, run_id: &str, change: impl FnOnce(&mut Journal) -> T) -> T {
        let mut journals = self.lock();
        journals.changes += 1;
        let journal = journals.runs.entry(run_id.to_owned()).or_default();
        journal.changed_at_epoch_ms = termloop_platform::current_epoch_ms();
        change(journal)
    }

    /// Something began. Its number ends it.
    fn begin(&self, run_id: &str, kind: AgentRunActivityKind, text: &str, max: usize) -> u64 {
        let text = self.readable(text);
        let withheld = may_not_be_public(&text);
        let text = bounded_excerpt(text.trim(), max);
        let entry = AgentRunActivityEntry {
            withheld,
            text: (!withheld && !text.is_empty()).then_some(text),
            ..AgentRunActivityEntry::new(kind, termloop_platform::current_epoch_ms())
        };
        let mut journals = self.lock();
        journals.changes += 1;
        let number = journals.changes;
        let journal = journals.runs.entry(run_id.to_owned()).or_default();
        journal.changed_at_epoch_ms = entry.at_epoch_ms;
        journal.under_way.push((number, entry));
        number
    }

    fn end(&self, run_id: &str, number: u64, end: impl FnOnce(&mut AgentRunActivityEntry)) {
        self.change(run_id, |journal| {
            let known = journal.under_way.iter().position(|(at, _)| *at == number);
            if let Some(known) = known {
                let (_, mut entry) = journal.under_way.remove(known);
                let now = termloop_platform::current_epoch_ms();
                entry.finished_at_epoch_ms = Some(now.max(entry.at_epoch_ms));
                end(&mut entry);
                journal.over.add(entry);
            }
        });
    }

    pub(crate) fn command_begins(&self, run_id: &str, command: &str) -> u64 {
        let kind = AgentRunActivityKind::Command;
        self.begin(run_id, kind, command, COMMAND_MAX_BYTES)
    }

    pub(crate) fn command_ends(&self, run_id: &str, number: u64, ended: Option<EndedCommand<'_>>) {
        if let Some(ended) = &ended {
            self.change(run_id, |journal| journal.commands.record(ended.exit_code));
        }
        let ended = ended.map(|ended| (ended.exit_code, self.readable(ended.output)));
        // One that lost its container has an end and no code.
        self.end(run_id, number, |entry| {
            if let Some((exit_code, output)) = ended {
                entry.exit_code = exit_code;
                entry.timed_out = exit_code.is_none();
                set_output(entry, &output);
            }
        });
    }

    pub(crate) fn submission_begins(&self, run_id: &str, text: &str) -> u64 {
        let kind = AgentRunActivityKind::Submission;
        self.begin(run_id, kind, text, COMMAND_MAX_BYTES)
    }

    pub(crate) fn submission_ends(
        &self,
        run_id: &str,
        number: u64,
        answer: SubmissionAnswer,
        reason: Option<&str>,
        output: Option<&str>,
    ) {
        let reason = reason.map(|reason| self.readable(reason));
        let output = self.readable(output.unwrap_or_default());
        self.end(run_id, number, |entry| {
            entry.answer = Some(answer);
            entry.reason = reason
                .filter(|reason| !reason.trim().is_empty() && !may_not_be_public(reason))
                .map(|reason| bounded_excerpt(reason.trim(), REASON_MAX_BYTES));
            set_output(entry, &output);
        });
    }

    pub(crate) fn said(&self, run_id: &str, at_epoch_ms: u64, text: &str) {
        let text = without_secrets(&self.readable(text));
        let entry = AgentRunActivityEntry {
            withheld: text.is_none(),
            text: text.map(|text| bounded_excerpt(text.trim(), AGENT_RUN_ACTIVITY_TEXT_MAX_BYTES)),
            ..AgentRunActivityEntry::new(AgentRunActivityKind::Said, at_epoch_ms)
        };
        self.change(run_id, |journal| journal.over.add(entry));
    }

    fn list_as(&self, run_id: &str, kind: AgentRunKind, id: &str) {
        let mut journals = self.lock();
        let journal = journals.runs.entry(run_id.to_owned()).or_default();
        journal.listed_as = Some((kind, id.to_owned()));
    }

    /// The run a container's or a turn's belongs to, while neither the
    /// features nor the history have it.
    fn listed_as(&self, kind: AgentRunKind, id: &str) -> Option<String> {
        let journals = self.lock();
        let mut runs = journals.runs.iter();
        runs.find(|(_, journal)| {
            journal
                .listed_as
                .as_ref()
                .is_some_and(|(known, known_id)| *known == kind && known_id == id)
        })
        .map(|(run_id, _)| run_id.clone())
    }

    fn activity(&self, run_id: &str) -> Option<AgentRunActivity> {
        let journals = self.lock();
        let journal = journals.runs.get(run_id)?;
        let mut activity = journal.over.clone();
        for (_, entry) in &journal.under_way {
            activity.add(entry.clone());
        }
        Some(activity)
    }

    /// What it is at, for how long, and with which command.
    fn now(&self, run_id: &str) -> Option<Value> {
        let journals = self.lock();
        let (_, entry) = journals.runs.get(run_id)?.under_way.last()?;
        let mut now = json!({"kind": entry.kind, "sinceEpochMs": entry.at_epoch_ms});
        if entry.kind == AgentRunActivityKind::Command
            && let Some(command) = &entry.text
        {
            now["command"] = json!(command);
        }
        Some(now)
    }

    pub(crate) fn commands(&self, run_id: &str) -> Option<PlaybookRunCommands> {
        self.lock().runs.get(run_id).map(|journal| journal.commands)
    }

    fn changes(&self) -> u64 {
        self.lock().changes
    }

    fn forget(&self, run_id: &str) {
        self.lock().runs.remove(run_id);
    }

    /// A run begins its journal a moment before the watch sees it.
    fn drop_unused(&self, is_used: impl Fn(&str) -> bool) {
        let now = termloop_platform::current_epoch_ms();
        self.lock().runs.retain(|run_id, journal| {
            is_used(run_id)
                || !journal.under_way.is_empty()
                || now.saturating_sub(journal.changed_at_epoch_ms) < UNUSED_MS
        });
    }
}

/// The end of what is `readable`: there a build says why it failed.
fn set_output(entry: &mut AgentRunActivityEntry, output: &str) {
    let Some(output) = without_secrets(output) else {
        entry.withheld = true;
        return;
    };
    let output = output.trim();
    let mut start = output
        .len()
        .saturating_sub(AGENT_RUN_ACTIVITY_TEXT_MAX_BYTES);
    while !output.is_char_boundary(start) {
        start += 1;
    }
    entry.output = (!output.is_empty()).then(|| output[start..].to_owned());
}
