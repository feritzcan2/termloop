//! From a mention to an approval: the real daemon in a process of its own,
//! against the fake Slack and a fake agent CLI. Both processes are this test
//! program again; nothing of the machine's own user is read.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use termloop_core::slack::SlackApi;
use termloop_platform::{
    SecureCredentialError, SecureCredentialKey, SecureCredentialStore, SecureSecret,
};
use tokio_tungstenite::tungstenite::Message;

use super::fake::{APP_KEY, BOT_KEY, FakeSlack, Instead};
use super::{eventually, has_buttons};

/// Set only for the daemon: where its Slack is.
const SLACK: &str = "TERMLOOP_TEST_SLACK";
/// Set only for the agent: the folder of its run.
const AGENT: &str = "TERMLOOP_TEST_AGENT";

/// The Slack of a daemon under test.
pub(in crate::app) fn slack_api() -> SlackApi {
    SlackApi::local(&std::env::var(SLACK).expect("a test's daemon has its own Slack"))
}

/// Never the keychain of whoever runs the tests.
pub(in crate::app) fn no_credentials() -> Arc<dyn SecureCredentialStore> {
    struct Nothing;
    impl SecureCredentialStore for Nothing {
        fn set(
            &self,
            _: &SecureCredentialKey,
            _: &SecureSecret,
        ) -> Result<(), SecureCredentialError> {
            Err(SecureCredentialError::Unavailable)
        }
        fn get(&self, _: &SecureCredentialKey) -> Result<SecureSecret, SecureCredentialError> {
            Err(SecureCredentialError::NotFound)
        }
        fn delete(&self, _: &SecureCredentialKey) -> Result<(), SecureCredentialError> {
            Err(SecureCredentialError::NotFound)
        }
    }
    Arc::new(Nothing)
}

fn test_name(name: &str) -> String {
    let module = module_path!();
    format!("{}::{name}", module.split_once("::").unwrap().1)
}

#[test]
#[ignore = "the daemon of the tests below"]
fn the_daemon() {
    if std::env::var_os(SLACK).is_some() {
        crate::main().unwrap();
    }
}

#[test]
#[ignore = "the agent of the tests below"]
fn the_agent() {
    let Some(run) = std::env::var_os(AGENT).map(PathBuf::from) else {
        return;
    };
    let args = std::fs::read(run.join("args")).unwrap();
    let args: Vec<_> = args.split(|byte| *byte == 0).collect();
    let config = args.iter().position(|arg| *arg == b"--mcp-config").unwrap();
    let config = std::str::from_utf8(args[config + 1]).unwrap();
    let config: Value = serde_json::from_slice(&std::fs::read(config).unwrap()).unwrap();
    let url = config["mcpServers"]["termloop_next"]["url"]
        .as_str()
        .unwrap();
    let address = url
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    // The test says when, and what.
    let answer = run.join("../../answer.json");
    let answer = (0..600)
        .find_map(|_| {
            std::thread::sleep(Duration::from_millis(50));
            std::fs::rename(&answer, run.join("answer.json")).ok()?;
            std::fs::read_to_string(run.join("answer.json")).ok()
        })
        .unwrap();
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    write!(
        stream,
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nMCP-Protocol-Version: 2025-06-18\r\n\
         Authorization: Bearer {}\r\nContent-Length: {}\r\n\r\n{answer}",
        std::env::var("TERMLOOP_MCP_TOKEN").unwrap(),
        answer.len(),
    )
    .unwrap();
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    std::fs::write(run.join("response"), response).unwrap();
}

pub(in crate::app) struct House {
    slack: FakeSlack,
    pub(in crate::app) directory: PathBuf,
    daemon: Option<Child>,
    record: Value,
    starts: usize,
    project: String,
    /// What the next daemon is told to be, or nothing.
    pub(in crate::app) product: Option<&'static str>,
}

impl Drop for House {
    fn drop(&mut self) {
        self.kill();
        if std::thread::panicking() {
            eprintln!("{}", self.log());
        }
        std::fs::remove_dir_all(&self.directory).ok();
    }
}

impl House {
    /// Connected, with the channel linked and Dana as approver. `None` where
    /// a script cannot stand in for the agent.
    pub(in crate::app) async fn open() -> Option<Self> {
        let mut house = Self::empty().await?;
        house.start().await;
        let agents = house.call("agent.capabilityList", json!({})).await;
        assert!(agents.to_string().contains("9.9.9 (a test)"), "{agents}");
        let folder = house.directory.join("project");
        let project = json!({ "name": "Payments API", "folderPath": folder });
        let project = house.call("project.create", project).await;
        house.project = project["id"].as_str().unwrap().to_owned();
        let keys = json!({ "botToken": BOT_KEY, "appToken": APP_KEY });
        house.call("slack.connect", keys).await;
        let link = json!({
            "projectId": house.project, "channelId": "CPAY", "approverIds": ["UDANA"],
        });
        house.call("slack.linkPut", link).await;
        house.connected().await;
        Some(house)
    }

    /// A home and a Slack for a Teams daemon that was not started yet.
    pub(in crate::app) async fn empty() -> Option<Self> {
        let directory = std::env::temp_dir().join(format!(
            "termloop-whole-{}",
            termloop_platform::generate_uuid_v4()
        ));
        for folder in ["home/.local/bin", "runs", "project", "tmp"] {
            std::fs::create_dir_all(directory.join(folder)).unwrap();
        }
        let bin = directory.join("home/.local/bin");
        let program = std::env::current_exe().unwrap();
        let agent = format!(
            "#!/bin/sh\n\
             case \"$1\" in\n\
             --version) echo '9.9.9 (a test)'; exit ;;\n\
             --help) printf '  %s\\n' --settings '--mcp-config <file>' --session-id --resume; exit ;;\n\
             esac\n\
             run='{runs}'/$(ls '{runs}' | wc -l | tr -d ' ')\n\
             mkdir \"$run\"\n\
             printf '%s\\0' \"$@\" > \"$run/args\"\n\
             {AGENT}=\"$run\" exec '{program}' --exact {test} --ignored --nocapture\n",
            runs = directory.join("runs").display(),
            program = program.display(),
            test = test_name("the_agent"),
        );
        if !termloop_platform::test_support::write_posix_cli_fixture(&bin, "claude", &agent) {
            std::fs::remove_dir_all(&directory).ok();
            return None;
        }
        // Whatever the machine has must not be found behind these.
        for name in ["codex", "gemini", "opencode", "gh", "az"] {
            termloop_platform::test_support::write_posix_cli_fixture(
                &bin,
                name,
                "#!/bin/sh\nexit 1\n",
            );
        }
        Some(Self {
            slack: FakeSlack::start().await,
            directory,
            daemon: None,
            record: Value::Null,
            starts: 0,
            project: String::new(),
            product: Some("teams"),
        })
    }

    fn spawn(&mut self) -> Child {
        self.starts += 1;
        let log = std::fs::File::create(self.directory.join(format!("log-{}", self.starts)));
        let mut daemon = Command::new(std::env::current_exe().unwrap());
        daemon
            .args([
                "--exact",
                &test_name("the_daemon"),
                "--ignored",
                "--nocapture",
            ])
            .env_clear()
            .env(SLACK, &*self.slack.base)
            .env("HOME", self.directory.join("home"))
            .env("TMPDIR", self.directory.join("tmp"))
            .env("PATH", "/usr/bin:/bin")
            .env("RUST_LOG", "debug")
            .env("TERMLOOP_STATE_DIR", self.directory.join("state"))
            .env("TERMLOOP_RUNTIME_DIR", self.directory.join("runtime"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log.unwrap());
        if let Some(product) = self.product {
            daemon.env(termloop_core::DAEMON_PRODUCT_VARIABLE, product);
        }
        daemon.spawn().unwrap()
    }

    /// Starts a daemon that has to refuse. Returns what it said.
    pub(in crate::app) fn start_is_refused(&mut self) -> String {
        let status = self.spawn().wait().unwrap();
        assert!(!status.success());
        assert!(!self.directory.join("runtime/runtime.json").exists());
        self.last_log()
    }

    pub(in crate::app) async fn start(&mut self) {
        let daemon = self.spawn();
        let pid = daemon.id();
        self.daemon = Some(daemon);
        let record = self.directory.join("runtime/runtime.json");
        for _ in 0..600 {
            if let Ok(bytes) = std::fs::read(&record)
                && let Ok(found) = serde_json::from_slice::<Value>(&bytes)
                && found["pid"] == pid
            {
                self.record = found;
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the daemon did not start");
    }

    /// As a crash does it: nothing is finished or written.
    pub(in crate::app) fn kill(&mut self) {
        if let Some(mut daemon) = self.daemon.take() {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
    }

    async fn crash_and_start(&mut self) {
        self.kill();
        eventually("the line is dropped", || !self.slack.is_connected()).await;
        self.start().await;
        self.connected().await;
    }

    pub(in crate::app) async fn connected(&self) {
        eventually("Slack is connected", || self.slack.is_connected()).await;
    }

    pub(in crate::app) async fn call(&self, method: &str, params: Value) -> Value {
        let answer = self.answer(method, params).await;
        assert!(
            answer.get("error").is_none_or(Value::is_null),
            "{method}: {answer}"
        );
        answer["result"].clone()
    }

    /// The whole answer, be it a refusal.
    pub(in crate::app) async fn answer(&self, method: &str, params: Value) -> Value {
        let url = self.record["controlUrl"].as_str().unwrap();
        let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let request = json!({
            "protocolVersion": termloop_contract::current::CONTRACT_IDENTITY,
            "id": "1",
            "token": self.record["token"],
            "method": method,
            "params": params,
        });
        socket
            .send(Message::text(request.to_string()))
            .await
            .unwrap();
        loop {
            let message = socket.next().await.unwrap().unwrap();
            let Message::Text(text) = message else {
                continue;
            };
            let answer: Value = serde_json::from_str(&text).unwrap();
            if answer["id"] == "1" {
                return answer;
            }
        }
    }

    /// The only request.
    async fn request(&self) -> Value {
        let requests = self.call("request.list", json!({})).await;
        let requests = requests["requests"].as_array().unwrap();
        assert_eq!(requests.len(), 1);
        let id = json!({ "requestId": requests[0]["id"] });
        self.call("request.get", id).await["request"].clone()
    }

    pub(in crate::app) async fn state_is(&self, state: &str) -> Value {
        for _ in 0..300 {
            let requests = self.call("request.list", json!({})).await;
            if requests["requests"][0]["state"] == state {
                return self.request().await;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never {state}: {}", self.request().await);
    }

    async fn decide(&self, decision: Value) {
        let request = self.request().await;
        let mut params = json!({
            "requestId": request["id"], "definitionId": request["definition"]["id"],
        });
        for (name, value) in decision.as_object().unwrap() {
            params[name] = value.clone();
        }
        let answer = self.call("request.decide", params).await;
        assert!(answer["refusal"].is_null(), "{answer}");
    }

    /// The agent's next run, or the one under way, answers with this. Returns
    /// the arguments it was started with.
    async fn agent_answers(&self, run: usize, tool: &str, arguments: Value) -> Vec<String> {
        let call = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        });
        let ready = self.directory.join("answer.part");
        std::fs::write(&ready, call.to_string()).unwrap();
        std::fs::rename(ready, self.directory.join("answer.json")).unwrap();
        let run = self.directory.join("runs").join(run.to_string());
        let response = run.join("response");
        eventually("the agent answered", || is_written(&response)).await;
        let response = std::fs::read_to_string(response).unwrap();
        assert!(response.contains("delivered"), "{response}");
        let args = std::fs::read(run.join("args")).unwrap();
        String::from_utf8(args)
            .unwrap()
            .split('\0')
            .map(str::to_owned)
            .collect()
    }

    async fn said(&self, thread: &str, count: usize) -> Vec<Value> {
        eventually("the bot said it", || {
            self.slack.world().said(thread).len() >= count
        })
        .await;
        let said = self.slack.world().said(thread);
        assert_eq!(said.len(), count, "{said:?}");
        said
    }

    /// Every post that was due is reported: nothing more is on its way.
    async fn all_is_said(&self, thread: &str, count: usize) -> Vec<Value> {
        let state = self.directory.join("state/state.v1.json");
        eventually("every post is reported", || {
            let state: Value =
                serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap_or_default();
            state["requests"][0]["posts"]
                .as_array()
                .is_none_or(Vec::is_empty)
        })
        .await;
        self.said(thread, count).await
    }

    fn log(&self) -> String {
        (1..=self.starts).map(|start| self.log_of(start)).collect()
    }

    /// What the newest daemon said.
    pub(in crate::app) fn last_log(&self) -> String {
        self.log_of(self.starts)
    }

    fn log_of(&self, start: usize) -> String {
        let log = std::fs::read(self.directory.join(format!("log-{start}")));
        String::from_utf8_lossy(&log.unwrap_or_default()).into_owned()
    }

    /// Someone asks the bot for something new.
    pub(in crate::app) fn someone_asks(&self) {
        self.slack
            .say("e1", "UOCTO", None, "<@UBOT> Export payments");
    }

    pub(in crate::app) fn slack_connections(&self) -> usize {
        self.slack.world().connections
    }

    /// The agent's run, as in `agent_answers`, asks something back.
    pub(in crate::app) async fn agent_asks_back(&self, run: usize) {
        self.agent_answers(run, "request_reply", question()).await;
    }

    /// Neither state nor logs hold a key, or a word nobody asked the bot to
    /// read.
    fn holds_nothing_it_should_not(&self, dropped: &[&str]) {
        let state = std::fs::read_to_string(self.directory.join("state/state.v1.json")).unwrap();
        let log = self.log();
        assert!(!log.is_empty());
        for text in [&state, &log] {
            for word in dropped.iter().chain(&["invented"]) {
                assert!(!text.contains(word), "{word}");
            }
        }
        // What people do ask is in the state, and never in a log.
        assert!(state.contains("Export") && !log.contains("Export"));
    }
}

fn is_written(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|file| file.len() > 0)
}

fn question() -> Value {
    json!({ "text": "One thing.", "questions": ["Which month?"] })
}

fn definition(title: &str) -> Value {
    json!({
        "title": title,
        "goal": "Dana can export the payments of a month.",
        "acceptanceCriteria": ["The file has every payment of the month."],
        "outOfScope": [],
    })
}

fn conversation(args: &[String], flag: &str) -> String {
    let at = args.iter().position(|arg| arg == flag);
    args[at.unwrap_or_else(|| panic!("no {flag}: {args:?}")) + 1].clone()
}

async fn an_idea_becomes_an_approved_definition(crash: bool) {
    let Some(mut house) = House::open().await else {
        return;
    };
    let slack = house.slack.clone();
    slack.say("c1", "UOCTO", None, "lunchtime anybody?");
    slack.say("c2", "UGUEST", None, "<@UBOT> a guest's idea");
    let thread = slack.say("e1", "UOCTO", None, "<@UBOT> Export payments");
    let first = house.agent_answers(0, "request_reply", question()).await;
    let conversation_id = conversation(&first, "--session-id");
    assert!(first.iter().any(|arg| arg.contains("Export payments")));
    let said = house.all_is_said(&thread, 1).await;
    assert!(said[0]["blocks"].to_string().contains("Which month?"));
    house.state_is("waitingForPerson").await;

    // An answer needs no mention, and none is lost while the daemon is away.
    if crash {
        house.kill();
        slack.write("UOCTO", Some(&thread), "The last one");
        house.crash_and_start().await;
    } else {
        slack.say("e2", "UOCTO", Some(&thread), "The last one");
    }
    let second = house
        .agent_answers(1, "request_define", definition("Export of a month"))
        .await;
    assert_eq!(conversation(&second, "--resume"), conversation_id);
    assert!(second.iter().any(|arg| arg.contains("The last one")));
    assert!(!second.iter().any(|arg| arg.contains("Export payments")));
    let shown = house.all_is_said(&thread, 2).await[1].clone();
    assert!(has_buttons(&shown));

    // Octo asked for it, but Dana decides.
    slack.press("p1", "UOCTO", &shown, "Approve");
    eventually("Octo is told", || slack.whispers("UOCTO").len() == 1).await;
    assert!(slack.whispers("UOCTO")[0].contains("Dana"));
    let request = house.state_is("waitingForApproval").await;
    assert_eq!(request["definition"]["title"], "Export of a month");

    // Thanks are no change. Until the agent answered nothing can be approved,
    // and then the same definition stands.
    slack.say("e2b", "UOCTO", Some(&thread), "thanks!");
    house.state_is("working").await;
    slack.press("p1b", "UDANA", &shown, "Approve");
    eventually("Dana is told", || slack.whispers("UDANA").len() == 1).await;
    assert!(slack.whispers("UDANA")[0].contains("after its reply"));
    let thanks = json!({ "text": "You are welcome." });
    house.agent_answers(2, "request_reply", thanks).await;
    let said = house.all_is_said(&thread, 3).await;
    assert!(has_buttons(&said[1]) && !has_buttons(&said[2]));
    assert!(said[2]["blocks"].to_string().contains("still stands"));
    house.state_is("waitingForApproval").await;
    if crash {
        // The button from before the thanks is as good as it was.
        slack.press("p1c", "UDANA", &shown, "Approve");
        let request = house.state_is("approved").await;
        assert_eq!(request["definition"]["title"], "Export of a month");
        let said = house.all_is_said(&thread, 4).await;
        assert!(!said.iter().any(has_buttons));
        house.holds_nothing_it_should_not(&["lunchtime", "a guest's idea"]);
        return;
    }

    slack.press("p2", "UDANA", &shown, "Change");
    let said = house.said(&thread, 4).await;
    assert!(said[3]["text"].as_str().unwrap().starts_with("Dana, what"));
    slack.say("e3", "UDANA", Some(&thread), "Refunds as well");
    let third = house
        .agent_answers(3, "request_define", definition("Export with refunds"))
        .await;
    assert_eq!(conversation(&third, "--resume"), conversation_id);
    let said = house.all_is_said(&thread, 5).await;
    assert!(!has_buttons(&said[1]) && has_buttons(&said[4]));

    // Whoever still sees the first one cannot approve it.
    slack.press("p3", "UDANA", &shown, "Approve");
    eventually("Dana is told", || slack.whispers("UDANA").len() == 2).await;
    assert!(slack.whispers("UDANA")[1].contains("no longer open"));
    house.state_is("waitingForApproval").await;

    slack.press("p4", "UDANA", &said[4], "Approve");
    let request = house.state_is("approved").await;
    assert_eq!(request["definition"]["title"], "Export with refunds");
    assert_eq!(request["definition"]["decidedBy"]["name"], "Dana");
    let said = house.all_is_said(&thread, 6).await;
    assert!(!said.iter().any(has_buttons));
    assert_eq!(said[5]["text"], "Dana approved the definition.");
    house.holds_nothing_it_should_not(&["lunchtime", "a guest's idea"]);
}

#[tokio::test]
async fn a_mention_becomes_an_approved_definition() {
    an_idea_becomes_an_approved_definition(false).await;
}

#[tokio::test]
async fn a_crash_between_question_and_answer_changes_nothing() {
    an_idea_becomes_an_approved_definition(true).await;
}

#[tokio::test]
async fn a_crash_after_posting_does_not_post_twice() {
    let Some(mut house) = House::open().await else {
        return;
    };
    let slack = house.slack.clone();
    // Slack has the message, and the daemon dies before it hears of it.
    slack.instead("chat.postMessage", Instead::Hang);
    let thread = slack.say("e1", "UOCTO", None, "<@UBOT> Export payments");
    house.agent_answers(0, "request_reply", question()).await;
    house.said(&thread, 1).await;
    assert_eq!(house.request().await["messages"][1]["delivery"], "waiting");
    house.crash_and_start().await;
    let said = house.all_is_said(&thread, 1).await;
    assert_eq!(
        house.request().await["messages"][1]["delivery"],
        "delivered"
    );
    assert_eq!(slack.world().count("chat.postMessage"), 1);
    // Nor does it take its own words for somebody's answer.
    assert!(said[0]["blocks"].to_string().contains("Which month?"));
    house.state_is("waitingForPerson").await;
}

#[tokio::test]
async fn a_thread_brings_what_was_said_and_hears_what_the_dashboard_decides() {
    let Some(house) = House::open().await else {
        return;
    };
    let slack = house.slack.clone();
    let first = slack.write("UDANA", None, "Export takes too long");
    let thread = first["ts"].as_str().unwrap().to_owned();
    slack.write("UGUEST", Some(&thread), "a guest's thought");
    slack.write("UOCTO", Some(&thread), "One month would do");
    // The mention alone is enough: the thread says the rest.
    slack.say("e1", "UOCTO", Some(&thread), "<@UBOT>");
    let args = house
        .agent_answers(0, "request_define", definition("Export of a month"))
        .await;
    let told = |word: &str| args.iter().any(|arg| arg.contains(word));
    assert!(told("Export takes too long") && told("One month would do"));
    assert!(!told("a guest's thought"));
    let said = house.all_is_said(&thread, 1).await;
    assert!(has_buttons(&said[0]));

    house
        .decide(json!({ "decision": "change", "text": "Refunds as well" }))
        .await;
    let args = house
        .agent_answers(1, "request_define", definition("Export with refunds"))
        .await;
    assert!(args.iter().any(|arg| arg.contains("Refunds as well")));
    let said = house.all_is_said(&thread, 3).await;
    let asked = said[1]["blocks"].to_string();
    assert!(asked.contains("Admin asked for a change") && asked.contains("Refunds as well"));
    assert!(!has_buttons(&said[0]) && has_buttons(&said[2]));

    house.decide(json!({ "decision": "approve" })).await;
    let said = house.all_is_said(&thread, 4).await;
    assert!(!said.iter().any(has_buttons));
    assert_eq!(said[3]["text"], "Admin approved the definition.");
    assert!(
        said[2]["blocks"]
            .to_string()
            .contains("Admin approved the definition.")
    );
    // Closed: an answer does nothing, a mention is told so.
    slack.say("e2", "UOCTO", Some(&thread), "<@UBOT> one more thing");
    eventually("Octo is told", || slack.whispers("UOCTO").len() == 1).await;
    house.state_is("approved").await;
    house.holds_nothing_it_should_not(&["a guest's thought", "one more thing"]);
}

#[tokio::test]
async fn an_approval_that_builds_says_so_and_starts_one_piece_of_work() {
    let Some(mut house) = House::open().await else {
        return;
    };
    // As if an admin had applied it, with an agent that is gone since: the
    // work waits, so no agent and no container starts here.
    house.kill();
    let path = house.directory.join("state/state.v1.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["request_flows"] = json!([{
        "projectId": state["projects"][0]["id"],
        "revision": 1,
        "build": { "teamAgentId": "gone", "baseBranch": "main" },
    }]);
    let project = json!({ "projectId": state["projects"][0]["id"] });
    std::fs::write(&path, state.to_string()).unwrap();
    house.crash_and_start().await;
    let slack = house.slack.clone();
    let thread = slack.say("e1", "UOCTO", None, "<@UBOT> Export payments");
    house
        .agent_answers(0, "request_define", definition("Export of a month"))
        .await;
    let shown = house.all_is_said(&thread, 1).await.remove(0);
    let blocks = shown["blocks"].to_string();
    assert!(
        blocks.contains("Approve and build") && blocks.contains("never merges"),
        "{blocks}"
    );

    // Not an approver, then one who clicks twice.
    slack.press("p1", "UOCTO", &shown, "Approve and build");
    eventually("Octo is told", || slack.whispers("UOCTO").len() == 1).await;
    let work = house.call("agentWork.list", project.clone()).await;
    assert_eq!(work["work"], json!([]));
    slack.press("p2", "UDANA", &shown, "Approve and build");
    slack.press("p3", "UDANA", &shown, "Approve and build");
    house.state_is("approved").await;
    let said = house.all_is_said(&thread, 3).await;
    assert_eq!(said[1]["text"], "Dana approved the definition.");
    assert!(
        said[2]["text"]
            .as_str()
            .unwrap()
            .starts_with("The build has not started yet: ")
    );
    house.crash_and_start().await;
    let request = house.state_is("approved").await;
    let work = house.call("agentWork.list", project.clone()).await;
    assert_eq!(work["work"].as_array().unwrap().len(), 1, "{work}");
    assert_eq!(work["work"][0]["request"]["requestId"], request["id"]);
    assert_eq!(request["build"]["workId"], work["work"][0]["id"]);
    house.all_is_said(&thread, 3).await;
}
