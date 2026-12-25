//! The uses of tools in a journal: one rule for every tool.

use serde_json::Value;
use termloop_domain::{
    AgentRunActivityEntry, AgentRunActivityKind, AgentRunToolInput, bounded_excerpt,
    may_not_be_public, one_line,
};

use super::super::private_addresses::PrivateAddresses;
use super::super::run_output::clean_text;
use super::{Journal, RunJournals};

const NAME_MAX_BYTES: usize = 100;
const INPUTS_MAX: usize = 20;
const INPUT_MAX_BYTES: usize = 1_000;
/// Of all inputs of one entry together.
const INPUTS_MAX_BYTES: usize = 4 * 1_024;
/// Beside what the agent said and ran, which they never push out here.
const ENTRIES_MAX: usize = 100;
const ENTRIES_MAX_BYTES: usize = 64 * 1_024;

/// A use of a tool, as the agent's own record has it.
pub struct ToolBegins<'a> {
    pub at_epoch_ms: u64,
    /// What its end is known by.
    pub id: &'a str,
    /// `None` for a tool of the agent program itself.
    pub server: Option<&'a str>,
    pub tool: &'a str,
    pub inputs: &'a [(String, Value)],
}

#[derive(Default)]
pub(super) struct ToolUses {
    /// Oldest first.
    entries: Vec<Uses>,
    pub(super) left_out: u32,
}

/// One entry: a use, or several of the same tool in a row.
struct Uses {
    entry: AgentRunActivityEntry,
    last_began_at: u64,
    under_way: Vec<String>,
}

impl ToolUses {
    pub(super) fn entries(&self) -> impl DoubleEndedIterator<Item = &AgentRunActivityEntry> {
        self.entries.iter().map(|uses| &uses.entry)
    }

    /// `is_apart` tells whether something else was between two times.
    fn begin(
        &mut self,
        id: &str,
        entry: AgentRunActivityEntry,
        is_apart: impl Fn(u64, u64) -> bool,
    ) {
        let at = entry.at_epoch_ms;
        // One of a server stands alone: its inputs are what it did.
        let in_a_row = self.entries.last_mut().filter(|last| {
            entry.server.is_none()
                && last.entry.server.is_none()
                && last.entry.text == entry.text
                && last.entry.withheld == entry.withheld
                && !is_apart(last.last_began_at, at)
        });
        if let Some(last) = in_a_row {
            last.entry.count = Some(last.entry.count.unwrap_or(1).saturating_add(1));
            last.entry.finished_at_epoch_ms = None;
            last.entry.inputs_cut |= entry.inputs_cut;
            for input in entry.inputs {
                add_input(&mut last.entry, input);
            }
            last.last_began_at = last.last_began_at.max(at);
            last.under_way.push(id.to_owned());
        } else {
            self.entries.push(Uses {
                entry,
                last_began_at: at,
                under_way: vec![id.to_owned()],
            });
        }
        self.trim();
    }

    /// Whether it was known and under way.
    fn end(&mut self, id: &str, at_epoch_ms: u64, failed: bool) -> bool {
        for uses in self.entries.iter_mut().rev() {
            let Some(known) = uses.under_way.iter().position(|known| known == id) else {
                continue;
            };
            uses.under_way.remove(known);
            if failed {
                uses.entry.failed = Some(uses.entry.failed.unwrap_or(0).saturating_add(1));
            }
            if uses.under_way.is_empty() {
                uses.entry.finished_at_epoch_ms = Some(at_epoch_ms.max(uses.last_began_at));
            }
            return true;
        }
        false
    }

    fn trim(&mut self) {
        let mut bytes = self
            .entries()
            .map(AgentRunActivityEntry::bytes)
            .sum::<usize>();
        while self.entries.len() > ENTRIES_MAX || bytes > ENTRIES_MAX_BYTES {
            bytes -= self.entries.remove(0).entry.bytes();
            self.left_out = self.left_out.saturating_add(1);
        }
    }
}

fn add_input(entry: &mut AgentRunActivityEntry, input: AgentRunToolInput) {
    let bytes = |input: &AgentRunToolInput| input.name.len() + input.text.len();
    let known = entry.inputs.iter().map(bytes).sum::<usize>();
    if entry.inputs.len() < INPUTS_MAX && known + bytes(&input) <= INPUTS_MAX_BYTES {
        entry.inputs.push(input);
    } else {
        entry.inputs_cut = true;
    }
}

/// `value` for people to read, or `None` when any text in it may hold a
/// secret. Each is looked at by itself: written as JSON it looks different.
fn readable(value: &Value, private: &PrivateAddresses) -> Option<Value> {
    let text = |text: &str| {
        let text = private.left_out_of(&clean_text(text)).into_owned();
        (!may_not_be_public(&text)).then_some(text)
    };
    Some(match value {
        Value::String(value) => Value::String(text(value)?),
        Value::Array(values) => values
            .iter()
            .map(|value| readable(value, private))
            .collect::<Option<_>>()?,
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(name, value)| Some((text(name)?, readable(value, private)?)))
                .collect::<Option<_>>()?,
        ),
        value => value.clone(),
    })
}

fn entry_of(begins: &ToolBegins<'_>, private: &PrivateAddresses) -> AgentRunActivityEntry {
    let name = |name: &str| {
        let name = readable(&Value::from(name), private)?;
        let name = one_line(name.as_str()?, NAME_MAX_BYTES);
        (!name.is_empty()).then_some(name)
    };
    let mut entry = AgentRunActivityEntry {
        text: name(begins.tool),
        server: begins.server.and_then(name),
        ..AgentRunActivityEntry::new(AgentRunActivityKind::Tool, begins.at_epoch_ms)
    };
    let inputs = begins
        .inputs
        .iter()
        .map(|(field, value)| Some((name(field)?, readable(value, private)?)))
        .collect::<Option<Vec<_>>>();
    entry.withheld = entry.text.is_none() || inputs.is_none();
    for (name, value) in inputs.into_iter().flatten() {
        let text = match value {
            Value::String(text) => text,
            Value::Null => continue,
            value => value.to_string(),
        };
        let text = text.trim();
        if !text.is_empty() {
            let text = bounded_excerpt(text, INPUT_MAX_BYTES);
            add_input(&mut entry, AgentRunToolInput { name, text });
        }
    }
    entry
}

impl RunJournals {
    pub fn tool_begins(&self, run_id: &str, begins: &ToolBegins<'_>) {
        let private = self.lock().private.clone();
        let entry = entry_of(begins, &private);
        self.change(run_id, |journal| {
            let Journal {
                over,
                under_way,
                tools,
                ..
            } = journal;
            tools.begin(begins.id, entry, |after, until| {
                let others = under_way.iter().map(|(_, entry)| entry);
                others
                    .chain(&over.entries)
                    .any(|entry| entry.at_epoch_ms > after && entry.at_epoch_ms <= until)
            });
        });
    }

    /// Nothing for one that is not known, like those that are not shown.
    pub fn tool_ends(&self, run_id: &str, id: &str, at_epoch_ms: u64, failed: bool) {
        let mut journals = self.lock();
        let Some(journal) = journals.runs.get_mut(run_id) else {
            return;
        };
        if journal.tools.end(id, at_epoch_ms, failed) {
            journal.changed_at_epoch_ms = termloop_platform::current_epoch_ms();
            journals.changes += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn begins(journals: &RunJournals, at: u64, server: Option<&str>, tool: &str, inputs: Value) {
        let inputs = inputs.as_object().unwrap().clone();
        journals.tool_begins(
            "run",
            &ToolBegins {
                at_epoch_ms: at,
                id: &at.to_string(),
                server,
                tool,
                inputs: &inputs.into_iter().collect::<Vec<_>>(),
            },
        );
    }

    fn entries(journals: &RunJournals) -> Vec<AgentRunActivityEntry> {
        journals.activity("run").unwrap().entries
    }

    #[test]
    fn a_use_shows_its_inputs_and_whether_it_failed() {
        let journals = RunJournals::default();
        let inputs = json!({"a": "Paid.\nThanks!", "b": {"x": [1, true]}, "c": null, "d": "z".repeat(5_000)});
        begins(&journals, 1, Some("Acme"), "post", inputs);
        let entry = entries(&journals).remove(0);
        assert!(entry.is_under_way());
        assert_eq!(entry.server.as_deref(), Some("Acme"));
        let shown = entry.inputs.iter().map(|input| input.text.as_str());
        let shown = shown.collect::<Vec<_>>();
        assert_eq!(shown[..2], ["Paid.\nThanks!", r#"{"x":[1,true]}"#]);
        assert!(shown[2].len() <= INPUT_MAX_BYTES && shown[2].ends_with('…'));
        let now = journals.now("run").unwrap();
        assert_eq!(
            now,
            json!({"kind": "tool", "sinceEpochMs": 1, "server": "Acme", "tool": "post"})
        );

        let changes = journals.changes();
        journals.tool_ends("run", "of another", 5, true);
        assert_eq!(journals.changes(), changes);
        journals.tool_ends("run", "1", 5, true);
        // What a second record says of the same end counts no more.
        journals.tool_ends("run", "1", 9, true);
        let entry = entries(&journals).remove(0);
        assert_eq!(
            (entry.finished_at_epoch_ms, entry.failed),
            (Some(5), Some(1))
        );
        assert!(journals.now("run").is_none());

        let many = (0..30).map(|at| (format!("f{at:02}"), json!(at)));
        begins(
            &journals,
            10,
            Some("Acme"),
            "post",
            Value::Object(many.collect()),
        );
        let entry = entries(&journals).remove(1);
        assert!(entry.inputs.len() == INPUTS_MAX && entry.inputs_cut);
    }

    #[test]
    fn one_that_may_hold_a_secret_shows_no_input() {
        let journals = RunJournals::default();
        journals.hide(PrivateAddresses::new(["dana@acme.example".into()]));
        for (at, inputs) in [
            json!({"to": "octo", "body": "token ghp_0123456789abcdef0123"}),
            // Behind a line break, which JSON writes as two characters.
            json!({"to": "octo", "blocks": [{"text": "a\nghp_0123456789abcdef0123"}]}),
            json!({"to": "octo", "fields": {"ghp_0123456789abcdef0123": 1}}),
            json!({"to": "octo", "late": format!("{} ghp_0123456789abcdef0123", "x".repeat(2_000))}),
            json!({"to": "octo@acme.example"}),
        ]
        .into_iter()
        .enumerate()
        {
            begins(&journals, at as u64, Some("Acme"), "post", inputs);
        }
        for entry in entries(&journals) {
            assert!(entry.withheld && entry.inputs.is_empty(), "{entry:?}");
            assert_eq!(entry.text.as_deref(), Some("post"));
        }
        begins(
            &journals,
            9,
            Some("Acme"),
            "post",
            json!({"to": ["Dana@acme.example"]}),
        );
        let entry = entries(&journals).pop().unwrap();
        assert_eq!(entry.inputs[0].text, r#"["<private address>"]"#);
    }

    #[test]
    fn built_in_uses_in_a_row_are_one_entry() {
        let journals = RunJournals::default();
        let read = |at: u64| {
            begins(
                &journals,
                at,
                None,
                "Read",
                json!({"path": format!("{at}.ts")}),
            )
        };
        read(1);
        read(2);
        journals.tool_ends("run", "2", 3, true);
        assert!(entries(&journals)[0].is_under_way());
        journals.tool_ends("run", "1", 4, false);
        read(5);
        journals.tool_ends("run", "5", 6, false);
        journals.said("run", 7, "I see.");
        read(8);
        begins(&journals, 9, None, "Glob", json!({}));
        for at in [10, 11] {
            begins(&journals, at, Some("Acme"), "post", json!({}));
        }
        let entries = entries(&journals);
        let seen = entries.iter().map(|entry| {
            let text = entry.text.as_deref().unwrap();
            (text, entry.count, entry.failed)
        });
        assert_eq!(
            seen.collect::<Vec<_>>(),
            [
                ("Read", Some(3), Some(1)),
                ("I see.", None, None),
                ("Read", None, None),
                ("Glob", None, None),
                ("post", None, None),
                ("post", None, None),
            ]
        );
        assert_eq!(entries[0].finished_at_epoch_ms, Some(6));
        let paths = entries[0].inputs.iter().map(|input| input.text.as_str());
        assert_eq!(paths.collect::<Vec<_>>(), ["1.ts", "2.ts", "5.ts"]);
    }

    #[test]
    fn many_uses_never_push_out_what_was_run() {
        let journals = RunJournals::default();
        let number = journals.command_begins("run", "npm test");
        journals.command_ends("run", number, None);
        for at in 0..300 {
            let long = json!({"text": "x".repeat(900)});
            begins(&journals, at, Some("Acme"), "post", long);
        }
        let activity = journals.activity("run").unwrap();
        assert!(activity.entries.len() <= ENTRIES_MAX + 1);
        assert_eq!(activity.entries.len() as u32 + activity.left_out, 301);
        assert_eq!(journals.commands_shown("run"), [Some("npm test".into())]);
    }
}
