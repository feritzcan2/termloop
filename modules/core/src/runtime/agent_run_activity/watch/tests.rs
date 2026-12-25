use std::io::Write as _;

use serde_json::json;
use termloop_domain::{AgentRunActivityKind as Kind, ResumeProvider, SubmissionAnswer};

use super::*;
use crate::runtime::playbook_evaluation::run_container::journals::EndedCommand;

const CONVERSATION: &str = "019f1dae-3bf3-73d1-b3c7-08ddbbd1f035";

/// The server's look at the agents of `runtime`, with what they say.
#[derive(Default)]
pub(crate) struct Watching(RunWatch);

impl Watching {
    pub(crate) fn hears(&mut self, runtime: &mut CoreRuntime, run_id: &str, text: &str) {
        self.looks(runtime);
        let journals = runtime.playbook_evaluation.journals();
        journals.said(run_id, termloop_platform::current_epoch_ms(), text);
    }

    /// Whether a run's own record says more now.
    pub(crate) fn looks(&mut self, runtime: &mut CoreRuntime) -> bool {
        let looked = self.0.look(runtime.runs_at_work(), &AtomicBool::new(false));
        runtime.keep_ended_run_activities(looked.ended)
    }
}

struct Setting {
    root: std::path::PathBuf,
    journals: RunJournals,
    watch: RunWatch,
}

impl Drop for Setting {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Setting {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "termloop-run-watch-{}",
            termloop_platform::generate_uuid_v4()
        ));
        std::fs::create_dir_all(root.join("projects/one")).unwrap();
        Self {
            root,
            journals: RunJournals::default(),
            watch: RunWatch::default(),
        }
    }

    fn says(&self, at_second: u32, text: &str) {
        let mut file = std::fs::File::options()
            .create(true)
            .append(true)
            .open(self.root.join(format!("projects/one/{CONVERSATION}.jsonl")))
            .unwrap();
        let record = json!({
            "sessionId": CONVERSATION, "type": "assistant",
            "timestamp": format!("1970-01-01T00:00:{at_second:02}Z"),
            "message": {"role": "assistant", "content": [{"type": "text", "text": text}]},
        });
        writeln!(file, "{record}").unwrap();
    }

    fn look(&mut self, at_work: bool) -> RunsLooked {
        let run = RunAtWork {
            run_id: "run".into(),
            project_id: "project".into(),
            kind: AgentRunKind::Work,
            id: "work".into(),
            since_epoch_ms: 10_000,
            told_in: Some(ToldIn {
                account: AgentAccountContext {
                    agent_id: "claude".into(),
                    account_id: "one".into(),
                    name: "One".into(),
                    config_directory: Some(self.root.clone()),
                },
                conversation: ResumeRef::for_provider(ResumeProvider::Claude, CONVERSATION.into()),
                folder: "/tmp/one".into(),
            }),
        };
        let at_work = RunsAtWork {
            runs: at_work.then_some(run).into_iter().collect(),
            journals: self.journals.clone(),
            signed_in: SignedInAccounts::with_claude_folder(self.root.clone()),
        };
        self.watch.look(at_work, &AtomicBool::new(false))
    }

    fn texts(&self) -> Vec<String> {
        let activity = self.journals.activity("run").unwrap_or_default();
        let entries = activity.entries.into_iter();
        entries.filter_map(|entry| entry.text).collect()
    }
}

#[test]
fn what_an_agent_says_is_followed_until_its_run_is_over() {
    let mut setting = Setting::new();
    // The conversation it goes on with holds another run's words.
    setting.says(9, "Of an earlier run.");
    setting.says(11, "I look at the build.");
    assert!(setting.look(true).changed);
    assert_eq!(setting.texts(), ["I look at the build."]);
    assert!(!setting.look(true).changed);

    setting.says(12, "It needs Ruby.\nI ask dana@acme.example\nand go on.");
    setting.says(13, "-----BEGIN PRIVATE KEY-----\nabc");
    let looked = setting.look(true);
    assert!(looked.changed && looked.ended.is_empty());
    let entries = setting.journals.activity("run").unwrap().entries;
    assert_eq!(
        entries[1].text.as_deref(),
        Some("It needs Ruby.\n[a line that may hold a secret was left out]\nand go on.")
    );
    assert!(entries[2].withheld && entries[2].text.is_none());

    // Its last words come with the end.
    setting.says(14, "Done.");
    let looked = setting.look(false);
    let [ended] = looked.ended.as_slice() else {
        panic!("one run ended");
    };
    assert_eq!(
        (ended.kind, ended.id.as_str()),
        (AgentRunKind::Work, "work")
    );
    let last = ended.activity.entries.last().unwrap();
    assert_eq!(last.text.as_deref(), Some("Done."));
    assert_eq!(last_words(&ended.activity).as_deref(), Some("Done."));
    // Until it is kept it can still be read, by the name the list has.
    let known = setting.journals.listed_as(AgentRunKind::Work, "work");
    assert_eq!(known.as_deref(), Some("run"));
    assert!(setting.look(false).ended.is_empty());
}

#[test]
fn the_signed_in_person_s_address_is_in_nothing_that_is_shown_or_kept() {
    let mut setting = Setting::new();
    std::fs::write(
        setting.root.join(".claude.json"),
        r#"{"oauthAccount":{"emailAddress":"dana@acme.example"}}"#,
    )
    .unwrap();
    setting.look(true);
    let number = setting
        .journals
        .command_begins("run", "git log --author=DANA@acme.example");
    let command = "git log --author=<private address>";
    assert_eq!(setting.journals.now("run").unwrap()["command"], command);
    let ended = EndedCommand {
        exit_code: Some(0),
        output: "by Dana@Acme.example yesterday",
    };
    setting.journals.command_ends("run", number, Some(ended));
    setting.says(12, "Nothing to do.\nAsk Dana@ACME.example about it.");
    let looked = setting.look(false);
    let activity = &looked.ended[0].activity;
    let output = activity
        .entries
        .iter()
        .find_map(|entry| entry.output.clone());
    assert_eq!(output.as_deref(), Some("by <private address> yesterday"));
    assert_eq!(
        last_words(activity).as_deref(),
        Some("Nothing to do. Ask <private address> about it.")
    );
    assert_eq!(
        setting.texts(),
        ["Nothing to do.\nAsk <private address> about it.", command]
    );
}

#[test]
fn a_command_shows_from_its_start_and_nothing_secret_shows() {
    let journals = RunJournals::default();
    let number = journals.command_begins("run", "npm ci\u{1b}[31m");
    let now = journals.now("run").unwrap();
    assert_eq!(
        (&now["kind"], &now["command"]),
        (&json!("command"), &json!("npm ci"))
    );
    assert!(now["sinceEpochMs"].as_u64().unwrap() > 0);
    let entries = journals.activity("run").unwrap().entries;
    assert!(entries[0].is_under_way());

    let output = format!(
        "{}\ntoken ghp_0123456789abcdef0123\nmissing: left-pad",
        "x".repeat(9_000)
    );
    let ended = EndedCommand {
        exit_code: Some(1),
        output: &output,
    };
    journals.command_ends("run", number, Some(ended));
    assert!(journals.now("run").is_none());
    let entry = journals.activity("run").unwrap().entries.remove(0);
    assert_eq!((entry.kind, entry.exit_code), (Kind::Command, Some(1)));
    let output = entry.output.unwrap();
    assert!(output.len() <= 4_096 && output.ends_with("missing: left-pad"));
    assert!(!output.contains("ghp_"));
    assert_eq!(journals.commands("run").unwrap().failed, 1);

    let number = journals.command_begins("run", "curl -H 'token: ghp_0123456789abcdef0123'");
    assert!(journals.now("run").unwrap().get("command").is_none());
    journals.command_ends("run", number, None);
    let entry = journals.activity("run").unwrap().entries.remove(1);
    assert!(entry.withheld && entry.text.is_none());
    assert!(entry.exit_code.is_none() && !entry.timed_out && !entry.is_under_way());
    // One that never ran to its end is in no count.
    assert_eq!(journals.commands("run").unwrap().ran, 1);

    let number = journals.submission_begins("run", "npm test");
    journals.submission_ends("run", number, SubmissionAnswer::Accepted, None, None);
    let entry = journals.activity("run").unwrap().entries.remove(2);
    assert_eq!(entry.answer, Some(SubmissionAnswer::Accepted));
}
