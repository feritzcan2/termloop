mod fake;
pub(in crate::app) mod whole;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use termloop_core::slack::{DefinitionContent, PostContent, SlackApi, SlackRefusal};
use termloop_core::{CoreError, CoreRuntime, RequestIntake};
use tokio::sync::watch;

use super::super::core_lock::MonitoredMutex;
use super::incoming::{EARLIER_UNREAD, NOT_LINKED};
use super::{Pace, Slack};
use fake::{APP_KEY, BOT_KEY, Desk, FakeSlack, Instead};

const QUICK: Pace = Pace {
    retry_first: Duration::from_millis(20),
    retry_max: Duration::from_millis(80),
    refused: Duration::from_secs(60),
    steady: Duration::ZERO,
    posts: Duration::from_millis(20),
    unclear: Duration::from_millis(20),
};

struct Office {
    slack: FakeSlack,
    desk: Arc<Desk>,
    core: MonitoredMutex<CoreRuntime>,
    project: String,
    news: Arc<AtomicUsize>,
    directory: std::path::PathBuf,
    stop: watch::Sender<bool>,
}

impl Drop for Office {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        std::fs::remove_dir_all(&self.directory).ok();
    }
}

/// Generous: under load a process takes long to start.
async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..3_000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened: {what}");
}

impl Office {
    /// A server with one Project and nothing of Slack.
    async fn new() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "termloop-slack-{}",
            termloop_platform::generate_uuid_v4()
        ));
        std::fs::create_dir_all(directory.join("project")).unwrap();
        let slack = FakeSlack::start().await;
        let mut core = CoreRuntime::open(
            directory.join("state.json"),
            termloop_terminal::TerminalService::default(),
            1,
        )
        .unwrap();
        core.configure_slack(&directory, SlackApi::local(&slack.base))
            .unwrap();
        let project = core
            .handle(
                "project.create",
                json!({ "name": "Payments API", "folderPath": directory.join("project") }),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        Self {
            slack,
            desk: Arc::default(),
            core: MonitoredMutex::new(core),
            project,
            news: Arc::default(),
            directory,
            stop: watch::channel(false).0,
        }
    }

    /// Connected, the channel linked with Dana as approver, and listening.
    async fn open() -> Self {
        let office = Self::new().await;
        office.connect().await.unwrap();
        office.link("CPAY", &["UDANA"]).await.unwrap();
        office.listen().await;
        office
    }

    async fn connect(&self) -> Result<(), CoreError> {
        let params = json!({ "botToken": BOT_KEY, "appToken": APP_KEY });
        let connect = self.core.lock().await.plan_slack_connect(params)?;
        connect.execute().await?;
        self.core.lock().await.forget_foreign_slack_links()
    }

    async fn link(&self, channel: &str, approvers: &[&str]) -> Result<(), CoreError> {
        let params = json!({
            "projectId": self.project, "channelId": channel, "approverIds": approvers,
        });
        let check = self.core.lock().await.plan_slack_link(&params)?;
        let checked = check.execute().await?;
        // Slack's clock is this one, and nothing is older than the link.
        let now = termloop_platform::current_epoch_ms() - 1;
        self.core.lock().await.put_slack_link(checked, now)
    }

    fn start(&self) {
        let core = self.core.clone();
        let (desk, news) = (self.desk.clone(), self.news.clone());
        let stop = self.stop.subscribe();
        tokio::spawn(async move {
            let connection = core.lock().await.slack_connection();
            Slack {
                core,
                connection,
                requests: desk,
                posts_due: Arc::default(),
                status_changed: Arc::new(move || {
                    news.fetch_add(1, Ordering::SeqCst);
                }),
                pace: QUICK,
            }
            .run(stop)
            .await;
        });
    }

    /// The daemon's part stops and starts, and reads its state again.
    async fn restart(&self) {
        self.stop.send(true).unwrap();
        eventually("the line is dropped", || !self.slack.is_connected()).await;
        self.stop.send_replace(false);
        let mut core = CoreRuntime::open(
            self.directory.join("state.json"),
            termloop_terminal::TerminalService::default(),
            2,
        )
        .unwrap();
        core.configure_slack(&self.directory, SlackApi::local(&self.slack.base))
            .unwrap();
        *self.core.lock().await = core;
        self.listen().await;
    }

    async fn listen(&self) {
        self.start();
        eventually("Slack is connected", || self.slack.is_connected()).await;
    }

    async fn status(&self) -> Value {
        let status = self.core.lock().await.slack_status();
        assert!(
            termloop_contract::current::validate_method_result("slack.status", &status),
            "{status}"
        );
        status
    }

    async fn status_is(&self, state: &str, reason: Option<&str>) {
        for _ in 0..3_000 {
            let status = self.status().await;
            if status["state"] == state && status["reason"].as_str() == reason {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never {state} {reason:?}: {}", self.status().await);
    }

    async fn acknowledged(&self, envelope: &str) {
        eventually(envelope, || self.slack.acknowledged(envelope)).await;
    }

    /// Everything the server wrote but the one private file.
    fn written(&self) -> String {
        std::fs::read_to_string(self.directory.join("state.json")).unwrap()
    }
}

fn definition(id: &str) -> PostContent {
    PostContent::Definition(DefinitionContent {
        request_id: "request-1".into(),
        definition_id: id.into(),
        title: "Refunds".into(),
        goal: "Pay back".into(),
        acceptance_criteria: vec!["A refund arrives".into()],
        out_of_scope: vec![],
        notes: None,
        builds: None,
    })
}

fn has_buttons(message: &Value) -> bool {
    message["blocks"].to_string().contains("termloop_approve")
}

#[tokio::test]
async fn nothing_is_stored_when_a_check_fails_and_each_failure_has_its_words() {
    use SlackRefusal as Refusal;
    let office = Office::new().await;
    office.start();
    let refused = async || match office.connect().await {
        Err(CoreError::SlackRefused(refusal)) => refusal,
        other => panic!("not refused: {other:?}"),
    };
    for (method, instead, expected) in [
        (
            "auth.test",
            Instead::Refuse("invalid_auth"),
            Refusal::BotTokenRejected,
        ),
        ("auth.test", Instead::Limit(9), Refusal::RateLimited),
        ("auth.test", Instead::Lose, Refusal::Unreachable),
        (
            "apps.connections.open",
            Instead::Refuse("invalid_auth"),
            Refusal::AppTokenRejected,
        ),
        (
            "apps.connections.open",
            Instead::Refuse("missing_scope"),
            Refusal::AppScopeMissing,
        ),
        (
            "apps.connections.open",
            Instead::Refuse("odd"),
            Refusal::SocketModeOff,
        ),
    ] {
        office.slack.instead(method, instead);
        assert_eq!(refused().await, expected);
    }
    office.slack.world().scopes = "chat:write,users:read".into();
    let missing = refused().await;
    assert!(
        missing
            .to_string()
            .contains("app_mentions:read, channels:history, channels:join")
    );
    office.slack.world().scopes = fake::SCOPES.into();
    office.slack.world().app_of_bot = "A0OTHER".into();
    assert_eq!(refused().await, Refusal::DifferentApps);
    let plan = |bot: &str, app: &str| json!({ "botToken": bot, "appToken": app });
    for (params, expected) in [
        (plan("invented", APP_KEY), Refusal::BotTokenMalformed),
        (plan(BOT_KEY, "invented"), Refusal::AppTokenMalformed),
    ] {
        match office.core.lock().await.plan_slack_connect(params) {
            Err(error @ CoreError::SlackRefused(_)) => {
                assert_eq!(error.to_string(), expected.to_string());
                assert!(!format!("{error:?}{error}").contains("invented"));
            }
            _ => panic!("it is refused"),
        }
    }
    assert_eq!(office.status().await["state"], "notConnected");
    assert!(!office.directory.join("slack").exists());
    assert!(!office.slack.is_connected());
}

#[tokio::test]
async fn the_keys_are_in_their_private_file_and_nowhere_else() {
    let office = Office::open().await;
    office.status_is("connected", None).await;
    let status = office.status().await;
    assert_eq!(status["workspaceName"], "Acme");
    assert_eq!(status["links"][0]["approvers"][0]["name"], "Dana");
    assert_eq!(status["links"][0]["botInChannel"], true);
    assert!(office.news.load(Ordering::SeqCst) > 0);
    let kept = std::fs::read_to_string(office.directory.join("slack/keys.json")).unwrap();
    assert!(kept.contains(BOT_KEY) && kept.contains(APP_KEY));
    assert!(office.written().contains("CPAY"));
    for text in [office.written(), status.to_string()] {
        assert!(!text.contains("invented"), "{text}");
    }

    // A restart connects by itself; deleting the keys ends it for good.
    let mut again = CoreRuntime::open(
        office.directory.join("state.json"),
        termloop_terminal::TerminalService::default(),
        2,
    )
    .unwrap();
    let api = SlackApi::local(&office.slack.base);
    again
        .configure_slack(&office.directory, api.clone())
        .unwrap();
    assert_eq!(again.slack_status()["state"], "connecting");
    let disconnect = office.core.lock().await.plan_slack_disconnect().unwrap();
    disconnect.execute().await.unwrap();
    eventually("the line is dropped", || !office.slack.is_connected()).await;
    let status = office.status().await;
    assert_eq!(status["state"], "notConnected");
    assert_eq!(status["links"][0]["channelId"], "CPAY");
    assert!(!office.directory.join("slack/keys.json").exists());

    // Unreadable keys are never taken for none.
    std::fs::write(office.directory.join("slack/keys.json"), "{}").unwrap();
    assert!(again.configure_slack(&office.directory, api).is_err());
    let status = again.slack_status();
    assert_eq!(
        (&status["state"], &status["reason"]),
        (&json!("disconnected"), &json!("storedUnreadable"))
    );
}

#[tokio::test]
async fn an_admin_links_only_channels_and_people_that_are_safe() {
    let office = Office::new().await;
    let refusal = |result: Result<(), CoreError>| match result {
        Err(CoreError::SlackRefused(refusal)) => refusal,
        other => panic!("not refused: {other:?}"),
    };
    assert_eq!(
        refusal(office.link("CPAY", &[]).await),
        SlackRefusal::NotConnected
    );
    office.connect().await.unwrap();
    assert_eq!(
        refusal(office.link("CELSEWHERE", &[]).await),
        SlackRefusal::ChannelNotVisible
    );
    assert_eq!(
        refusal(office.link("CSHARED", &[]).await),
        SlackRefusal::ChannelShared
    );
    for person in ["UGUEST", "USTRANGER", "UNOBODY"] {
        assert_eq!(
            refusal(office.link("CPAY", &[person]).await),
            SlackRefusal::ApproverNotAllowed
        );
    }
    office.link("CPAY", &["UDANA"]).await.unwrap();

    let core = office.core.lock().await;
    let list = core
        .plan_slack_channels(&json!({ "query": "#Pay" }))
        .unwrap();
    let people = core
        .plan_slack_people(&json!({ "channelId": "CPAY" }))
        .unwrap();
    drop(core);
    assert_eq!(
        list.execute().await.unwrap(),
        json!({ "truncated": false, "channels": [{
            "id": "CPAY", "name": "payments", "isPrivate": true, "botInChannel": true,
            "projectId": office.project,
        }] })
    );
    assert_eq!(
        people.execute().await.unwrap(),
        json!({ "truncated": false, "people": [
            { "id": "UDANA", "name": "Dana" }, { "id": "UOCTO", "name": "Octo" },
        ] })
    );

    // Another workspace starts without links, and the old ones stay away.
    office.slack.world().workspace = "T2".into();
    office.connect().await.unwrap();
    assert_eq!(office.status().await["links"], json!([]));
    assert!(!office.written().contains("CPAY"));
    office.slack.world().workspace = "T1".into();
    office.connect().await.unwrap();
    assert_eq!(office.status().await["links"], json!([]));
}

#[tokio::test]
async fn linking_a_public_channel_and_nothing_else_makes_the_bot_join_it() {
    let office = Office::open().await;
    let slack = &office.slack;
    let list = async || {
        let list = office.core.lock().await;
        let list = list.plan_slack_channels(&json!({ "query": "op" })).unwrap();
        list.execute().await.unwrap()["channels"].clone()
    };
    let row = json!([{
        "id": "COPS", "name": "operations", "isPrivate": false, "botInChannel": false,
    }]);
    assert_eq!(list().await, row);
    assert_eq!(list().await, row);
    assert_eq!(slack.world().count("conversations.list"), 1);
    // Its people can be chosen before the bot is in it, if Slack shows them.
    let people = async || {
        let plan = office.core.lock().await;
        let plan = plan
            .plan_slack_people(&json!({ "channelId": "COPS" }))
            .unwrap();
        plan.execute().await
    };
    assert_eq!(
        people().await.unwrap()["people"].as_array().unwrap().len(),
        2
    );
    slack.instead("conversations.members", Instead::Refuse("not_in_channel"));
    assert!(matches!(
        people().await,
        Err(CoreError::SlackRefused(SlackRefusal::PeopleHidden))
    ));

    // Refused for another reason, it does not join.
    assert!(office.link("COPS", &["UGUEST"]).await.is_err());
    assert!(office.link("CSHARED", &[]).await.is_err());
    assert_eq!(slack.world().count("conversations.join"), 0);
    for (error, expected) in [
        (
            Instead::Refuse("app_cannot_join_channel"),
            SlackRefusal::JoinRefused,
        ),
        (Instead::Refuse("no_permission"), SlackRefusal::JoinRefused),
        (
            Instead::Refuse("missing_scope"),
            SlackRefusal::ScopesMissing(vec!["unknown".into()]),
        ),
        (Instead::Limit(3), SlackRefusal::RateLimited),
    ] {
        slack.instead("conversations.join", error);
        match office.link("COPS", &["UDANA"]).await {
            Err(CoreError::SlackRefused(refusal)) => assert_eq!(refusal, expected),
            other => panic!("not refused: {other:?}"),
        }
        assert_eq!(office.status().await["links"].as_array().unwrap().len(), 1);
    }
    office.link("COPS", &["UDANA"]).await.unwrap();
    let joined = slack.world().count("conversations.join");
    assert_eq!(office.status().await["links"][1]["botInChannel"], true);

    // Somebody removes the bot: it stays out until an admin links again.
    slack.world().channels[1]["is_member"] = false.into();
    slack.instead("conversations.history", Instead::Refuse("not_in_channel"));
    slack.instead("conversations.history", Instead::Refuse("not_in_channel"));
    slack.hang_up();
    for _ in 0..3_000 {
        if office.status().await["links"][1]["botInChannel"] == false {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(office.status().await["links"][1]["botInChannel"], false);
    assert_eq!(slack.world().count("conversations.join"), joined);
    // Dana may still approve, wherever she is a member meanwhile.
    let asked = slack.world().count("conversations.members");
    office.link("COPS", &["UDANA"]).await.unwrap();
    assert_eq!(slack.world().count("conversations.members"), asked);
    assert_eq!(slack.world().count("conversations.join"), joined + 1);
    assert_eq!(office.status().await["links"][1]["botInChannel"], true);

    // Without the link the bot stays there, and does nothing.
    let remove = json!({ "channelId": "COPS" });
    office.core.lock().await.remove_slack_link(&remove).unwrap();
    slack.world().channels[1]["is_archived"] = true.into();
    assert!(matches!(
        office.link("COPS", &[]).await,
        Err(CoreError::SlackRefused(SlackRefusal::ChannelArchived))
    ));
}

#[tokio::test]
async fn a_mention_that_was_turned_down_never_starts_a_request_later() {
    let office = Office::open().await;
    let slack = &office.slack;
    let mut mentions = Vec::new();
    for (envelope, no) in [
        ("e1", RequestIntake::TooManyOpen),
        ("e2", RequestIntake::AgentUnavailable),
    ] {
        *office.desk.no.lock().unwrap() = Some(no);
        let mention = slack.write("UDANA", None, "<@UBOT> a private idea");
        slack.tell(envelope, "CPAY", "app_mention", &mention);
        office.acknowledged(envelope).await;
        mentions.push(mention);
    }
    assert_eq!(slack.whispers("UDANA").len(), 2);
    *office.desk.no.lock().unwrap() = None;
    assert!(!office.written().contains("a private idea"));

    // There is room again, the daemon starts again and reads what it missed.
    slack.write("UOCTO", None, "<@UBOT> missed");
    office.restart().await;
    eventually("the missed one is found", || {
        !office.desk.texts().is_empty()
    })
    .await;
    // Slack may also send one of them again.
    slack.tell("e3", "CPAY", "message", &mentions[0]);
    office.acknowledged("e3").await;
    assert_eq!(office.desk.texts(), [["missed"]]);
    assert_eq!(slack.whispers("UDANA").len(), 2);

    // Nor does what was said in a channel before it was linked.
    let early = slack.write("UDANA", None, "<@UBOT> too early");
    slack.world().messages.last_mut().unwrap().0 = "COPS".into();
    slack.tell("e4", "COPS", "app_mention", &early);
    office.acknowledged("e4").await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    office.link("COPS", &[]).await.unwrap();
    office.restart().await;
    slack.say("e5", "UOCTO", None, "<@UBOT> last");
    office.acknowledged("e5").await;
    assert_eq!(office.desk.texts(), [["missed"], ["last"]]);
}

#[tokio::test]
async fn a_mention_starts_one_request_and_answers_need_none() {
    let office = Office::open().await;
    let slack = &office.slack;
    // Slack tells of a mention twice, in any order, and again when unsure.
    let idea = slack.write("UDANA", None, "<@UBOT> refund &lt;fast&gt;");
    let thread = idea["ts"].as_str().unwrap().to_owned();
    slack.tell("e1", "CPAY", "app_mention", &idea);
    slack.tell("e2", "CPAY", "message", &idea);
    slack.tell("e1-again", "CPAY", "app_mention", &idea);
    slack.say("e3", "UOCTO", Some(&thread), "within a day");
    for envelope in ["e1", "e2", "e1-again", "e3"] {
        office.acknowledged(envelope).await;
    }
    assert_eq!(office.desk.texts(), [["refund <fast>", "within a day"]]);
    {
        let requests = office.desk.requests.lock().unwrap();
        let first = &requests[0].messages[0];
        assert!(first.starts && first.earlier.is_empty());
        assert_eq!(
            (&*first.person.name, &*first.channel_name),
            ("Dana", "payments")
        );
        assert_eq!(
            first.permalink.as_deref(),
            Some("https://acme.slack.com/archives/CPAY")
        );
        assert_eq!(first.project_id, office.project);
    }

    // Everybody else and everything else is dropped, and acknowledged.
    let asked = slack.world().count("users.info");
    let mut bot = slack.write("UOCTO", Some(&thread), "<@UBOT> from an App");
    bot["bot_id"] = "BOTHER".into();
    slack.tell("e4", "CPAY", "message", &bot);
    let mut edited = slack.write("UDANA", Some(&thread), "edited");
    edited["subtype"] = "message_changed".into();
    slack.tell("e5", "CPAY", "message", &edited);
    slack.say("e6", "UDANA", None, "lunch, anybody?");
    office.acknowledged("e6").await;
    assert_eq!(slack.world().count("users.info"), asked);
    slack.say("e7", "UGUEST", Some(&thread), "<@UBOT> me too");
    slack.say("e8", "USTRANGER", None, "<@UBOT> start something");
    slack.say("e9", "UNOBODY", None, "<@UBOT> start something");
    office.acknowledged("e9").await;
    assert_eq!(office.desk.texts(), [["refund <fast>", "within a day"]]);
    assert!(slack.world().sent("chat.postEphemeral").is_empty());
    assert!(!office.written().contains("lunch"));

    // A closed request says so, to the one who asks.
    office.desk.requests.lock().unwrap()[0].open = false;
    slack.say("e10", "UDANA", Some(&thread), "<@UBOT> one more thing");
    slack.say("e11", "UOCTO", Some(&thread), "thanks!");
    office.acknowledged("e11").await;
    assert_eq!(slack.whispers("UDANA").len(), 1);
    assert!(slack.whispers("UOCTO").is_empty());
}

#[tokio::test]
async fn an_unlinked_channel_gets_one_line_for_one_person() {
    let office = Office::open().await;
    let slack = &office.slack;
    let idea = slack.write("UDANA", None, "<@UBOT> refunds");
    slack.tell("e1", "COPS", "app_mention", &idea);
    slack.tell("e2", "COPS", "message", &idea);
    let chat = slack.write("UDANA", None, "no mention");
    slack.tell("e3", "COPS", "message", &chat);
    let guest = slack.write("UGUEST", None, "<@UBOT> hello");
    slack.tell("e4", "COPS", "message", &guest);
    office.acknowledged("e4").await;
    let whispers = slack.world().sent("chat.postEphemeral");
    assert_eq!(whispers.len(), 1);
    assert_eq!(
        (&*whispers[0]["channel"], &*whispers[0]["user"]),
        ("COPS", "UDANA")
    );
    assert_eq!(whispers[0]["text"], NOT_LINKED);
    assert!(office.desk.texts().is_empty());
    assert_eq!(slack.world().count("chat.postMessage"), 0);
}

#[tokio::test]
async fn what_could_not_be_kept_is_not_acknowledged_and_is_found_again() {
    let office = Office::open().await;
    *office.desk.broken.lock().unwrap() = 2;
    office.slack.say("e1", "UDANA", None, "<@UBOT> refunds");
    eventually("it is recorded after all", || {
        !office.desk.texts().is_empty()
    })
    .await;
    assert_eq!(office.desk.texts(), [["refunds"]]);
    assert!(!office.slack.acknowledged("e1"));
    // Slack does not know the person for a moment: the same.
    office.slack.world().users.remove("UOCTO");
    office.slack.instead("users.info", Instead::Lose);
    office.slack.world().users.insert(
        "UOCTO".into(),
        json!({ "id": "UOCTO", "team_id": "T1", "real_name": "Octo" }),
    );
    office.slack.say("e2", "UOCTO", None, "<@UBOT> payouts");
    eventually("it is recorded too", || office.desk.texts().len() == 2).await;
    assert!(!office.slack.acknowledged("e2"));
}

#[tokio::test]
async fn a_new_connection_reads_what_was_missed() {
    let office = Office::open().await;
    let slack = &office.slack;
    let thread = slack.say("e1", "UDANA", None, "<@UBOT> refunds");
    office.acknowledged("e1").await;
    let chat = slack.write("UOCTO", None, "a chat that is no request");
    let chat = chat["ts"].as_str().unwrap();
    // Nobody is told of these.
    slack.write("UOCTO", Some(&thread), "within a day");
    slack.write("UGUEST", Some(&thread), "not from me");
    let missed = slack.write("UDANA", None, "<@UBOT> payouts");
    slack.write("UOCTO", missed["ts"].as_str(), "weekly");
    slack.write("UOCTO", Some(chat), "good idea");
    slack.write("UDANA", Some(chat), "<@UBOT> do this");
    slack.write("UOCTO", Some(chat), "soon please");
    let mut old = slack.write("UDANA", None, "<@UBOT> long ago");
    old["ts"] = "1000000000.000100".into();
    slack.world().messages.last_mut().unwrap().1 = old;

    // Slack renews the connection; the news waits for what was missed.
    slack.send(json!({ "type": "disconnect", "reason": "refresh_requested" }));
    eventually("everything is found", || {
        office.desk.texts().iter().flatten().count() == 6
    })
    .await;
    let mut texts = office.desk.texts();
    texts.sort();
    assert_eq!(
        texts,
        [
            vec!["do this", "soon please"],
            vec!["payouts", "weekly"],
            vec!["refunds", "within a day"]
        ]
    );
    {
        let requests = office.desk.requests.lock().unwrap();
        let from_chat = requests.iter().find(|kept| kept.thread == chat).unwrap();
        let earlier: Vec<_> = from_chat.messages[0]
            .earlier
            .iter()
            .map(|one| &*one.text)
            .collect();
        assert_eq!(earlier, ["a chat that is no request", "good idea"]);
    }
    // Once more changes nothing.
    let opened = slack.world().count("apps.connections.open");
    slack.hang_up();
    eventually("connected again", || {
        slack.world().count("apps.connections.open") > opened && slack.is_connected()
    })
    .await;
    slack.say("e2", "UDANA", Some(&thread), "done");
    office.acknowledged("e2").await;
    assert_eq!(office.desk.texts().iter().flatten().count(), 7);
}

#[tokio::test]
async fn a_request_in_the_middle_of_a_thread_knows_what_came_before() {
    let office = Office::open().await;
    let slack = &office.slack;
    let first = slack.write("UDANA", None, "refunds take too long");
    let thread = first["ts"].as_str().unwrap();
    slack.write("UGUEST", Some(thread), "from a guest");
    slack.write("USTRANGER", Some(thread), "from elsewhere");
    let mut app = slack.write("UOCTO", Some(thread), "from an App");
    app["bot_id"] = "BOTHER".into();
    slack.world().messages.last_mut().unwrap().1 = app;
    let mut file = slack.write("UOCTO", Some(thread), "");
    file["files"] = json!([{ "id": "F1" }]);
    slack.world().messages.last_mut().unwrap().1 = file;
    for number in 0..55 {
        slack.write("UOCTO", Some(thread), &format!("point {number}"));
    }
    let mention = slack.write("UDANA", Some(thread), "<@UBOT> please do this");
    slack.write("UOCTO", Some(thread), "after the mention");
    slack.instead("conversations.replies", Instead::Lose);
    slack.instead("conversations.replies", Instead::Limit(1));
    slack.tell("e1", "CPAY", "app_mention", &mention);
    slack.tell("e2", "CPAY", "message", &mention);
    office.acknowledged("e2").await;
    slack.say("e3", "UOCTO", Some(thread), "and soon");
    office.acknowledged("e3").await;

    assert_eq!(office.desk.texts(), [["please do this", "and soon"]]);
    let requests = office.desk.requests.lock().unwrap();
    assert_eq!(requests[0].thread, thread);
    let earlier = &requests[0].messages[0].earlier;
    assert_eq!(earlier.len(), 50);
    assert_eq!(
        (&*earlier[0].text, &*earlier[49].text),
        ("point 5", "point 54")
    );
    assert_eq!(earlier[0].person.name, "Octo");
    assert!(
        earlier
            .windows(2)
            .all(|two| two[0].sent_at_epoch_ms < two[1].sent_at_epoch_ms)
    );
    assert!(requests[0].messages[1].earlier.is_empty());
    assert!(slack.world().said(thread).is_empty());
}

#[tokio::test]
async fn the_earlier_messages_are_only_of_people_who_count() {
    let office = Office::open().await;
    let slack = &office.slack;
    let first = slack.write("UDANA", None, "refunds take too long");
    let thread = first["ts"].as_str().unwrap();
    slack.write("UGUEST", Some(thread), "from a guest");
    slack.write("USTRANGER", Some(thread), "from elsewhere");
    slack.write("UNOBODY", Some(thread), "from nobody");
    slack.write("UBOT", Some(thread), "from the bot");
    slack.write("UOCTO", Some(thread), "two days would do");
    slack.say("e1", "UDANA", Some(thread), "<@UBOT> please");
    office.acknowledged("e1").await;
    let requests = office.desk.requests.lock().unwrap();
    let earlier = &requests[0].messages[0].earlier;
    let texts: Vec<_> = earlier.iter().map(|one| &*one.text).collect();
    assert_eq!(texts, ["refunds take too long", "two days would do"]);
}

#[tokio::test]
async fn a_thread_that_cannot_be_read_starts_with_the_mention_and_says_so_once() {
    let office = Office::open().await;
    let slack = &office.slack;
    let first = slack.write("UDANA", None, "refunds take too long");
    let thread = first["ts"].as_str().unwrap();
    for _ in 0..3 {
        slack.instead("conversations.replies", Instead::Lose);
    }
    slack.say("e1", "UDANA", Some(thread), "<@UBOT> please do this");
    slack.say("e2", "UOCTO", Some(thread), "yes");
    office.acknowledged("e2").await;
    assert_eq!(office.desk.texts(), [["please do this", "yes"]]);
    assert!(
        office.desk.requests.lock().unwrap()[0].messages[0]
            .earlier
            .is_empty()
    );
    let said = slack.world().said(thread);
    assert_eq!(said.len(), 1);
    assert_eq!(said[0]["text"], EARLIER_UNREAD);
}

#[tokio::test]
async fn files_are_mentioned_once_per_request() {
    let office = Office::open().await;
    let slack = &office.slack;
    let mut idea = slack.write("UDANA", None, "<@UBOT> like this picture");
    slack.tell("e1", "CPAY", "app_mention", &idea);
    idea["files"] = json!([{ "id": "F1" }]);
    idea["subtype"] = "file_share".into();
    slack.tell("e2", "CPAY", "message", &idea);
    let thread = idea["ts"].as_str().unwrap();
    let mut second = slack.write("UDANA", Some(thread), "");
    second["files"] = json!([{ "id": "F2" }]);
    slack.tell("e3", "CPAY", "message", &second);
    office.acknowledged("e3").await;
    assert_eq!(office.desk.texts(), [["like this picture"]]);
    assert_eq!(slack.world().said(thread).len(), 1);
}

#[tokio::test]
async fn a_post_whose_answer_got_lost_is_not_sent_twice_and_the_order_holds() {
    let office = Office::open().await;
    let slack = &office.slack;
    let thread = slack.say("e1", "UDANA", None, "<@UBOT> refunds");
    office.acknowledged("e1").await;
    slack.instead("chat.postMessage", Instead::Lose);
    slack.instead("chat.postMessage", Instead::Limit(1));
    let reply = |text: &str| PostContent::Reply {
        text: text.into(),
        questions: vec![],
        started_over: false,
        definition_stands: false,
    };
    office.desk.post("p1", &thread, reply("first <!channel>"));
    office.desk.post("p2", &thread, reply("second"));
    eventually("both are there", || office.desk.delivered("p2")).await;
    let said = slack.world().said(&thread);
    let texts: Vec<_> = said
        .iter()
        .map(|one| one["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, ["first &lt;!channel&gt;", "second"]);
    assert_eq!(
        office.desk.delivered.lock().unwrap()[0].1,
        said[0]["ts"].as_str().unwrap()
    );
    let sent = slack.world().sent("chat.postMessage");
    assert_eq!(
        (&*sent[0]["unfurl_links"], &*sent[0]["unfurl_media"]),
        ("false", "false")
    );

    // A channel the bot was thrown out of waits; one an admin took away does
    // not.
    slack.instead("conversations.replies", Instead::Refuse("not_in_channel"));
    office.desk.post("p3", &thread, reply("third"));
    eventually("the post waits", || {
        office
            .desk
            .posts
            .lock()
            .unwrap()
            .iter()
            .any(|(_, at)| *at > 0)
    })
    .await;
    assert_eq!(office.status().await["links"][0]["botInChannel"], false);
    let params = json!({ "channelId": "CPAY" });
    office.core.lock().await.remove_slack_link(&params).unwrap();
    office.desk.post("p4", "1700000000.000100", reply("fourth"));
    eventually("it is given up", || {
        *office.desk.given_up.lock().unwrap() == ["p4"]
    })
    .await;
    assert_eq!(slack.world().said(&thread).len(), 2);
}

#[tokio::test]
async fn only_an_approver_approves_exactly_what_is_shown() {
    let office = Office::open().await;
    let slack = &office.slack;
    let thread = slack.say("e1", "UDANA", None, "<@UBOT> refunds");
    office.acknowledged("e1").await;
    office.desk.post("p1", &thread, definition("d1"));
    office.desk.post("p2", &thread, definition("d2"));
    eventually("both are there", || office.desk.delivered("p2")).await;
    let said = slack.world().said(&thread);
    // As after a turn that failed.
    slack.press("c0", "UDANA", &said[1], "Approve");
    office.acknowledged("c0").await;
    assert!(slack.whispers("UDANA")[0].contains("write in this thread to have it try again"));
    office.desk.requests.lock().unwrap()[0].definition = Some("d2".into());
    assert!(!has_buttons(&said[0]) && has_buttons(&said[1]));
    assert!(
        said[0]["blocks"]
            .to_string()
            .contains("Replaced by a newer")
    );

    slack.press("c1", "UOCTO", &said[1], "Approve");
    slack.press("c2", "UGUEST", &said[1], "Approve");
    slack.press("c3", "UOCTO", &said[1], "Change");
    office.acknowledged("c3").await;
    assert!(
        slack
            .whispers("UOCTO")
            .iter()
            .all(|line| line.contains("Dana"))
    );
    assert_eq!(slack.whispers("UOCTO").len(), 2);
    assert!(slack.whispers("UGUEST").is_empty());
    // Dana may no more, from this moment.
    office.link("CPAY", &["UOCTO"]).await.unwrap();
    slack.press("c4", "UDANA", &said[1], "Approve");
    office.acknowledged("c4").await;
    assert!(office.desk.requests.lock().unwrap()[0].open);

    // Asking for a change asks for words, once.
    slack.press("c5", "UOCTO", &said[1], "Change");
    slack.press("c6", "UOCTO", &said[1], "Change");
    office.acknowledged("c6").await;
    assert_eq!(slack.world().said(&thread).len(), 3);
    assert!(has_buttons(&slack.world().said(&thread)[1]));

    // A click on what somebody still sees of the first definition.
    let mut stale = said[1].clone();
    let text = stale["blocks"].to_string().replace("d2", "d1");
    stale["blocks"] = serde_json::from_str(&text).unwrap();
    slack.press("c7", "UOCTO", &stale, "Approve");
    office.acknowledged("c7").await;
    assert!(
        slack
            .whispers("UOCTO")
            .last()
            .unwrap()
            .contains("no longer open")
    );

    slack.press("c8", "UOCTO", &said[1], "Approve");
    slack.press("c9", "UOCTO", &said[1], "Approve");
    office.acknowledged("c9").await;
    let by = office.desk.requests.lock().unwrap()[0].approved_by.clone();
    assert_eq!(by.unwrap().id, "UOCTO");
    eventually("everybody sees it", || office.desk.delivered("approved")).await;
    let said = slack.world().said(&thread);
    assert!(!said.iter().any(has_buttons));
    assert!(
        said[1]["blocks"]
            .to_string()
            .contains("Octo approved the definition.")
    );
}

#[tokio::test]
async fn refused_keys_are_not_tried_in_a_loop() {
    for (method, refusal, reason) in [
        ("auth.test", "token_revoked", "tokenRejected"),
        ("apps.connections.open", "invalid_auth", "tokenRejected"),
        ("apps.connections.open", "missing_scope", "scopeMissing"),
    ] {
        let office = Office::new().await;
        office.connect().await.unwrap();
        office.slack.instead(method, Instead::Refuse(refusal));
        let before = office.slack.world().count("auth.test");
        office.start();
        office.status_is("disconnected", Some(reason)).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(office.slack.world().count("auth.test"), before + 1);
    }
    let office = Office::new().await;
    office.connect().await.unwrap();
    office.slack.world().scopes = "chat:write".into();
    office.start();
    office.status_is("disconnected", Some("scopeMissing")).await;
    let missing = office.status().await["missingScopes"].to_string();
    assert!(missing.contains("users:read") && !missing.contains("chat:write"));
    // New keys are used at once.
    office.slack.world().scopes = fake::SCOPES.into();
    office.connect().await.unwrap();
    office.status_is("connected", None).await;
}

#[tokio::test]
async fn a_limit_is_waited_out_and_a_lost_line_comes_back() {
    let office = Office::new().await;
    office.connect().await.unwrap();
    office
        .slack
        .instead("apps.connections.open", Instead::Limit(1));
    office.start();
    office.status_is("disconnected", Some("rateLimited")).await;
    office.status_is("connected", None).await;
    let opened = office.slack.world().count("apps.connections.open");
    office.slack.hang_up();
    eventually("a new connection", || {
        office.slack.world().count("apps.connections.open") > opened
    })
    .await;
    office.status_is("connected", None).await;
    // The daemon stops, and so does the line.
    office.stop.send(true).unwrap();
    eventually("the line is dropped", || !office.slack.is_connected()).await;
}
