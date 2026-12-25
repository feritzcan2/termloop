use std::io::Write as _;

use serde_json::json;
use termloop_domain::{AgentRunActivityKind as Kind, ResumeProvider, SubmissionAnswer};

use super::*;
use termloop_teams_containers::journals::EndedCommand;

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
        self.records(
            at_second,
            "assistant",
            json!([{"type": "text", "text": text}]),
        );
    }

    fn records(&self, at_second: u32, role: &str, content: Value) {
        let mut file = std::fs::File::options()
            .create(true)
            .append(true)
            .open(self.root.join(format!("projects/one/{CONVERSATION}.jsonl")))
            .unwrap();
        let record = json!({
            "sessionId": CONVERSATION, "type": role,
            "timestamp": format!("1970-01-01T00:00:{at_second:02}Z"),
            "message": {"role": role, "content": content},
        });
        writeln!(file, "{record}").unwrap();
    }

    fn look(&mut self, at_work: bool) -> RunsLooked {
        let run = self.run();
        self.looks_at(at_work.then_some(run).into_iter().collect(), false)
    }

    fn run(&self) -> RunAtWork {
        RunAtWork {
            run_id: "run".into(),
            project_id: "project".into(),
            kind: AgentRunKind::Work,
            id: "work".into(),
            session_id: "session".into(),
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
        }
    }

    fn looks_at(&mut self, runs: Vec<RunAtWork>, agent_runs: bool) -> RunsLooked {
        let at_work = RunsAtWork {
            runs,
            agents: agent_runs
                .then(|| "session".to_owned())
                .into_iter()
                .collect(),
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
    let activity = ended.activity.as_ref().unwrap();
    let last = activity.entries.last().unwrap();
    assert_eq!(last.text.as_deref(), Some("Done."));
    assert_eq!(last_words(activity).as_deref(), Some("Done."));
    // Until it is kept it can still be read, by the name the list has.
    let known = setting.journals.listed_as(AgentRunKind::Work, "work");
    assert_eq!(known.as_deref(), Some("run"));
    assert!(setting.look(false).ended.is_empty());
}

#[test]
fn an_agent_is_read_on_after_its_run_until_it_ends() {
    let mut setting = Setting::new();
    setting.says(11, "I look at it.");
    let run = setting.run();
    setting.looks_at(vec![run], true);
    let ended = setting.looks_at(Vec::new(), true).ended.remove(0);
    // At once, for the server may stop.
    assert!(ended.ended_now && !ended.is_last && ended.activity.is_some());
    assert!(setting.looks_at(Vec::new(), true).ended.is_empty());

    setting.says(12, "Sent, and all is well.");
    let ended = setting.looks_at(Vec::new(), true).ended.remove(0);
    assert!(!ended.ended_now && !ended.is_last);
    assert_eq!(ended.activity.unwrap().entries.len(), 2);
    let ended = setting.look(false).ended.remove(0);
    assert!(ended.is_last && ended.activity.is_none());
    assert!(setting.watch.followed.is_empty());
}

#[test]
fn an_agent_that_does_not_end_or_goes_on_with_another_run_is_let_go() {
    let mut setting = Setting::new();
    setting.says(11, "Done.");
    let run = setting.run();
    setting.looks_at(vec![run], true);
    assert!(!setting.looks_at(Vec::new(), true).ended[0].is_last);
    let followed = setting.watch.followed.get_mut("run").unwrap();
    followed.over_since = Instant::now().checked_sub(LAST_WORDS_WITHIN);
    assert!(setting.looks_at(Vec::new(), true).ended[0].is_last);

    let mut setting = Setting::new();
    setting.says(11, "Done.");
    let run = setting.run();
    setting.looks_at(vec![run], true);
    setting.says(12, "Bye.");
    setting.says(20, "Of the next run.");
    let next = RunAtWork {
        run_id: "next".into(),
        since_epoch_ms: 20_000,
        ..setting.run()
    };
    assert!(setting.looks_at(vec![next], true).ended[0].is_last);
    assert_eq!(setting.texts(), ["Done.", "Bye."]);
    let next = setting.journals.activity("next").unwrap();
    assert_eq!(next.entries.len(), 1);
}

#[test]
fn a_use_of_a_tool_is_followed_and_its_answer_is_not_kept() {
    let mut setting = Setting::new();
    let uses = |id: &str, name: &str, input: Value| json!([{"type": "tool_use", "id": id, "name": name, "input": input}]);
    let send = "mcp__claude_ai_Slack__slack_send_message";
    // Of the run before.
    setting.records(9, "assistant", uses("0", send, json!({"message": "Old"})));
    let input = json!({"channel": "C1", "message": "Payments API is out"});
    setting.records(11, "assistant", uses("1", send, input));
    let own = "mcp__termloop_next__outside_action_report";
    setting.records(12, "assistant", uses("2", own, json!({"message": "x"})));
    assert!(setting.look(true).changed);
    let now = setting.journals.now("run").unwrap();
    assert_eq!(
        (&now["server"], &now["tool"]),
        (&json!("Slack"), &json!("send message"))
    );

    let answers = json!([
        {"type": "tool_result", "tool_use_id": "0", "content": "private"},
        {"type": "tool_result", "tool_use_id": "1", "content": "private"},
        {"type": "tool_result", "tool_use_id": "2", "content": "private"},
    ]);
    setting.records(13, "user", answers);
    let ended = setting.look(false).ended.remove(0);
    let entries = ended.activity.unwrap().entries;
    let [entry] = entries.as_slice() else {
        panic!("one use: {entries:?}");
    };
    assert_eq!((entry.kind, entry.failed), (Kind::Tool, None));
    assert_eq!(entry.finished_at_epoch_ms, Some(13_000));
    assert_eq!(entry.inputs[1].text, "Payments API is out");
    assert!(!json!(entries).to_string().contains("private"));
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
    let activity = looked.ended[0].activity.as_ref().unwrap();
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

#[test]
fn an_activity_from_before_tools_were_kept_still_loads() {
    let entry = json!({"kind": "command", "atEpochMs": 1, "finishedAtEpochMs": 2, "text": "npm test", "exitCode": 0});
    let stored = json!({"entries": [entry], "leftOut": 3});
    let activity = serde_json::from_value::<AgentRunActivity>(stored.clone()).unwrap();
    assert!(activity.entries[0].inputs.is_empty());
    assert_eq!(json!(activity), stored);
}
