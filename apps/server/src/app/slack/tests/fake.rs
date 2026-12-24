//! A Slack on this machine: its Web API, its socket, and requests that live
//! in memory.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Path, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use termloop_core::slack::PostContent;
use termloop_core::{
    IncomingRequestMessage, OpenRequestThread, RequestChange, RequestIntake, RequestPerson,
    RequestPostRetry, RequestRefusal,
};
use tokio::sync::broadcast;

use super::super::requests::{NotRecorded, Requests, ThreadPost};

pub(super) const BOT_KEY: &str = "xoxb-invented-bot-key";
pub(super) const APP_KEY: &str = "xapp-1-A0TERMLOOP-invented-app-key";
pub(super) const SCOPES: &str = "app_mentions:read,channels:read,groups:read,channels:history,channels:join,groups:history,chat:write,users:read";

pub(super) type Fields = HashMap<String, String>;

/// What Slack does with the next call of a method instead of answering it.
pub(super) enum Instead {
    Refuse(&'static str),
    Limit(u64),
    /// Does it, and then the answer gets lost.
    Lose,
    /// Does it and never answers.
    Hang,
}

#[derive(Default)]
pub(super) struct World {
    pub(super) workspace: String,
    pub(super) scopes: String,
    pub(super) app_of_bot: String,
    pub(super) users: HashMap<String, Value>,
    pub(super) channels: Vec<Value>,
    /// Channel and message, in the order they were sent.
    pub(super) messages: Vec<(String, Value)>,
    pub(super) calls: Vec<(String, Fields)>,
    pub(super) instead: HashMap<String, VecDeque<Instead>>,
    pub(super) acknowledged: Vec<String>,
    pub(super) connections: usize,
    clock: u64,
}

#[derive(Clone)]
pub(super) struct FakeSlack {
    world: Arc<Mutex<World>>,
    frames: broadcast::Sender<String>,
    pub(super) base: Arc<str>,
}

fn decode(value: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = value.as_bytes();
    while let Some((first, tail)) = rest.split_first() {
        if *first == b'%' {
            let hex = std::str::from_utf8(&tail[..2]).unwrap();
            bytes.push(u8::from_str_radix(hex, 16).unwrap());
            rest = &tail[2..];
        } else {
            bytes.push(*first);
            rest = tail;
        }
    }
    String::from_utf8(bytes).unwrap()
}

impl World {
    /// The time of the next message: now, and later than the one before.
    pub(super) fn next_ts(&mut self) -> String {
        self.clock = (self.clock + 1).max(termloop_platform::current_epoch_ms());
        format!("{}.{:03}000", self.clock / 1_000, self.clock % 1_000)
    }

    pub(super) fn count(&self, method: &str) -> usize {
        self.calls.iter().filter(|(name, _)| name == method).count()
    }

    pub(super) fn sent(&self, method: &str) -> Vec<Fields> {
        self.calls
            .iter()
            .filter(|(name, _)| name == method)
            .map(|(_, fields)| fields.clone())
            .collect()
    }

    /// What the bot said in a thread, as it stands now.
    pub(super) fn said(&self, thread: &str) -> Vec<Value> {
        self.messages
            .iter()
            .filter(|(_, message)| message["thread_ts"] == thread && message["user"] == "UBOT")
            .map(|(_, message)| message.clone())
            .collect()
    }

    fn answer(&mut self, method: &str, fields: &Fields, base: &str) -> Value {
        let field = |name: &str| fields.get(name).cloned().unwrap_or_default();
        let at = |ts: &Value| termloop_core::slack::slack_ts_micros(ts.as_str().unwrap());
        match method {
            "auth.test" => json!({
                "ok": true, "team_id": self.workspace, "team": "Acme", "user_id": "UBOT",
                "user": "termloop", "bot_id": "BBOT",
            }),
            "bots.info" => json!({ "ok": true, "bot": { "app_id": self.app_of_bot } }),
            "apps.connections.open" => json!({
                "ok": true,
                "url": format!("{}/socket?ticket=invented-ticket", base.replace("http", "ws")),
            }),
            "conversations.list" => json!({ "ok": true, "channels": self.channels }),
            "conversations.info" | "conversations.join" => {
                let id = field("channel");
                let channel = self.channels.iter_mut().find(|known| known["id"] == id);
                match channel {
                    Some(channel) => {
                        if method == "conversations.join" {
                            assert!(channel["is_private"].is_null(), "only by invitation");
                            channel["is_member"] = true.into();
                        }
                        json!({ "ok": true, "channel": channel })
                    }
                    None => json!({ "ok": false, "error": "channel_not_found" }),
                }
            }
            "conversations.members" => json!({
                "ok": true, "members": self.users.keys().collect::<Vec<_>>(),
            }),
            "users.info" => match self.users.get(&field("user")) {
                Some(user) => json!({ "ok": true, "user": user }),
                None => json!({ "ok": false, "error": "user_not_found" }),
            },
            "conversations.replies" => {
                let (thread, oldest) = (field("ts"), Value::from(field("oldest")));
                let after = termloop_core::slack::slack_ts_micros(oldest.as_str().unwrap());
                let messages: Vec<_> = self
                    .messages
                    .iter()
                    .filter(|(channel, message)| {
                        *channel == field("channel")
                            && (message["ts"] == thread || message["thread_ts"] == thread)
                            && (message["ts"] == thread || at(&message["ts"]) > after)
                    })
                    .map(|(_, message)| message.clone())
                    .collect();
                json!({ "ok": true, "messages": messages })
            }
            "conversations.history" => {
                let mut messages: Vec<_> = self
                    .messages
                    .iter()
                    .filter(|(channel, message)| {
                        *channel == field("channel") && message["thread_ts"].is_null()
                    })
                    .map(|(_, message)| {
                        let mut message = message.clone();
                        let latest = self
                            .messages
                            .iter()
                            .rfind(|(_, reply)| reply["thread_ts"] == message["ts"]);
                        if let Some((_, latest)) = latest {
                            message["latest_reply"] = latest["ts"].clone();
                        }
                        message
                    })
                    .collect();
                messages.reverse();
                json!({ "ok": true, "messages": messages })
            }
            "chat.postMessage" => {
                let ts = self.next_ts();
                self.messages.push((
                    field("channel"),
                    json!({
                        "ts": ts, "thread_ts": field("thread_ts"), "user": "UBOT",
                        "bot_id": "BBOT", "text": field("text"),
                        "blocks": serde_json::from_str::<Value>(&field("blocks")).unwrap(),
                        "metadata": serde_json::from_str::<Value>(&field("metadata")).unwrap(),
                    }),
                ));
                json!({ "ok": true, "ts": ts })
            }
            "chat.update" => {
                let message = self
                    .messages
                    .iter_mut()
                    .find(|(_, message)| message["ts"] == field("ts"));
                let (_, message) = message.unwrap();
                message["blocks"] = serde_json::from_str(&field("blocks")).unwrap();
                json!({ "ok": true })
            }
            "chat.postEphemeral" => json!({ "ok": true }),
            "chat.getPermalink" => json!({
                "ok": true,
                "permalink": format!("https://acme.slack.com/archives/{}", field("channel")),
            }),
            other => panic!("an unexpected call: {other}"),
        }
    }
}

async fn api(
    State(slack): State<FakeSlack>,
    Path(method): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let fields: Fields = std::str::from_utf8(&body)
        .unwrap()
        .split('&')
        .filter_map(|field| field.split_once('='))
        .map(|(name, value)| (name.to_owned(), decode(value)))
        .collect();
    let key = headers["authorization"].to_str().unwrap();
    let expected = if method == "apps.connections.open" {
        APP_KEY
    } else {
        BOT_KEY
    };
    assert_eq!(key, format!("Bearer {expected}"));
    assert!(!fields.values().any(|value| value.contains("invented")));
    let instead = {
        let mut world = slack.world();
        world.calls.push((method.clone(), fields.clone()));
        let waiting = world.instead.get_mut(&method);
        waiting.and_then(VecDeque::pop_front)
    };
    if matches!(instead, Some(Instead::Hang)) {
        slack.world().answer(&method, &fields, &slack.base);
        std::future::pending::<()>().await;
    }
    let mut world = slack.world();
    match instead {
        Some(Instead::Refuse(error)) => {
            return axum::Json(json!({ "ok": false, "error": error })).into_response();
        }
        Some(Instead::Limit(seconds)) => {
            let after = [("retry-after", seconds.to_string())];
            return (StatusCode::TOO_MANY_REQUESTS, after).into_response();
        }
        Some(Instead::Lose) => {
            world.answer(&method, &fields, &slack.base);
            return StatusCode::BAD_GATEWAY.into_response();
        }
        Some(Instead::Hang) | None => {}
    }
    let answer = world.answer(&method, &fields, &slack.base);
    let scopes = [("x-oauth-scopes", world.scopes.clone())];
    (scopes, axum::Json(answer)).into_response()
}

async fn socket(State(slack): State<FakeSlack>, upgrade: WebSocketUpgrade) -> Response {
    let frames = slack.frames.subscribe();
    upgrade.on_upgrade(move |socket| talk(slack, socket, frames))
}

async fn talk(slack: FakeSlack, mut socket: WebSocket, mut frames: broadcast::Receiver<String>) {
    let hello = json!({ "type": "hello", "num_connections": 1 }).to_string();
    if socket.send(Message::text(hello)).await.is_err() {
        return;
    }
    slack.world().connections += 1;
    loop {
        tokio::select! {
            frame = frames.recv() => {
                let Ok(frame) = frame else { break };
                if frame == "hang up" || socket.send(Message::text(frame)).await.is_err() {
                    break;
                }
            }
            message = socket.recv() => match message {
                Some(Ok(Message::Text(text))) => {
                    let ack: Value = serde_json::from_str(&text).unwrap();
                    let id = ack["envelope_id"].as_str().unwrap().to_owned();
                    slack.world().acknowledged.push(id);
                }
                Some(Ok(_)) => {}
                _ => break,
            }
        }
    }
    slack.world().connections -= 1;
}

impl FakeSlack {
    pub(super) async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let person = |id: &str, name: &str| json!({ "id": id, "team_id": "T1", "profile": { "display_name": name } });
        let mut users = HashMap::new();
        for (id, name) in [("UDANA", "Dana"), ("UOCTO", "Octo")] {
            users.insert(id.to_owned(), person(id, name));
        }
        let mut guest = person("UGUEST", "Guest");
        guest["is_restricted"] = true.into();
        users.insert("UGUEST".into(), guest);
        let mut stranger = person("USTRANGER", "Stranger");
        stranger["team_id"] = "T9".into();
        users.insert("USTRANGER".into(), stranger);
        let slack = Self {
            world: Arc::new(Mutex::new(World {
                workspace: "T1".into(),
                scopes: SCOPES.into(),
                app_of_bot: "A0TERMLOOP".into(),
                users,
                channels: vec![
                    json!({ "id": "CPAY", "name": "payments", "is_private": true, "is_member": true }),
                    json!({ "id": "COPS", "name": "operations" }),
                    json!({ "id": "CSHARED", "name": "partners", "is_ext_shared": true }),
                ],
                ..World::default()
            })),
            frames: broadcast::channel(64).0,
            base: format!("http://{}", listener.local_addr().unwrap()).into(),
        };
        let router = Router::new()
            .route("/socket", get(socket))
            .route("/{method}", post(api))
            .with_state(slack.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        slack
    }

    pub(super) fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    pub(super) fn instead(&self, method: &str, instead: Instead) {
        let mut world = self.world();
        let waiting = world.instead.entry(method.to_owned()).or_default();
        waiting.push_back(instead);
    }

    /// Somebody writes in a channel; nobody is told yet.
    pub(super) fn write(&self, user: &str, thread: Option<&str>, text: &str) -> Value {
        let mut world = self.world();
        let ts = world.next_ts();
        let mut message = json!({ "type": "message", "user": user, "text": text, "ts": ts });
        if let Some(thread) = thread {
            message["thread_ts"] = thread.into();
        }
        world.messages.push(("CPAY".into(), message.clone()));
        message
    }

    /// Slack tells the bot about a message in `channel`.
    pub(super) fn tell(&self, envelope: &str, channel: &str, kind: &str, message: &Value) {
        let mut event = message.clone();
        event["type"] = kind.into();
        event["channel"] = channel.into();
        self.send(json!({
            "type": "events_api", "envelope_id": envelope,
            "payload": { "type": "event_callback", "event": event },
        }));
    }

    /// Somebody writes, and the bot is told.
    pub(super) fn say(
        &self,
        envelope: &str,
        user: &str,
        thread: Option<&str>,
        text: &str,
    ) -> String {
        let message = self.write(user, thread, text);
        self.tell(envelope, "CPAY", "message", &message);
        message["ts"].as_str().unwrap().to_owned()
    }

    /// Somebody presses a button of `message`.
    pub(super) fn press(&self, envelope: &str, user: &str, message: &Value, label: &str) {
        let blocks = message["blocks"].as_array().unwrap();
        let buttons = blocks.iter().find(|block| block["type"] == "actions");
        let action = buttons.unwrap()["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|button| button["text"]["text"] == label)
            .unwrap();
        self.send(json!({
            "type": "interactive", "envelope_id": envelope,
            "payload": {
                "type": "block_actions", "user": { "id": user, "team_id": "T1" },
                "container": { "channel_id": "CPAY", "message_ts": message["ts"] },
                "actions": [action],
            },
        }));
    }

    pub(super) fn send(&self, frame: Value) {
        let _ = self.frames.send(frame.to_string());
    }

    pub(super) fn hang_up(&self) {
        let _ = self.frames.send("hang up".into());
    }

    pub(super) fn acknowledged(&self, envelope: &str) -> bool {
        self.world().acknowledged.iter().any(|id| id == envelope)
    }

    pub(super) fn is_connected(&self) -> bool {
        self.world().connections > 0
    }

    /// The lines only `user` saw.
    pub(super) fn whispers(&self, user: &str) -> Vec<String> {
        self.world()
            .sent("chat.postEphemeral")
            .into_iter()
            .filter(|fields| fields["user"] == user)
            .map(|fields| fields["text"].clone())
            .collect()
    }
}

pub(super) struct Kept {
    pub(super) id: String,
    pub(super) thread: String,
    pub(super) messages: Vec<IncomingRequestMessage>,
    pub(super) open: bool,
    pub(super) definition: Option<String>,
    pub(super) approved_by: Option<RequestPerson>,
}

#[derive(Default)]
pub(super) struct Desk {
    pub(super) requests: Mutex<Vec<Kept>>,
    pub(super) posts: Mutex<Vec<(ThreadPost, u64)>>,
    pub(super) delivered: Mutex<Vec<(String, String)>>,
    pub(super) given_up: Mutex<Vec<String>>,
    /// So many of the next messages cannot be stored.
    pub(super) broken: Mutex<usize>,
    /// The next messages are answered with this.
    pub(super) no: Mutex<Option<RequestIntake>>,
}

impl Desk {
    pub(super) fn post(&self, id: &str, thread: &str, content: PostContent) {
        self.posts.lock().unwrap().push((
            ThreadPost {
                id: id.into(),
                channel_id: "CPAY".into(),
                thread_key: thread.into(),
                open_definition_id: content.definition_id().map(str::to_owned),
                content,
                waiting_since_epoch_ms: termloop_platform::current_epoch_ms(),
            },
            0,
        ));
    }

    /// What was recorded, request by request.
    pub(super) fn texts(&self) -> Vec<Vec<String>> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|kept| kept.messages.iter().map(|one| one.text.clone()).collect())
            .collect()
    }

    pub(super) fn delivered(&self, id: &str) -> bool {
        self.delivered
            .lock()
            .unwrap()
            .iter()
            .any(|(post, _)| post == id)
    }
}

impl Requests for Desk {
    async fn receive(&self, message: IncomingRequestMessage) -> Result<RequestIntake, NotRecorded> {
        let mut broken = self.broken.lock().unwrap();
        if *broken > 0 {
            *broken -= 1;
            return Err(NotRecorded);
        }
        if let Some(no) = self.no.lock().unwrap().clone() {
            return Ok(no);
        }
        let mut requests = self.requests.lock().unwrap();
        let known = requests.iter().any(|kept| {
            kept.messages.iter().any(|one| {
                one.channel_id == message.channel_id && one.message_key == message.message_key
            })
        });
        if known {
            return Ok(RequestIntake::Duplicate);
        }
        if let Some(kept) = requests
            .iter_mut()
            .find(|kept| kept.thread == message.thread_key)
        {
            if !kept.open {
                return Ok(RequestIntake::Closed);
            }
            kept.messages.push(message);
            return Ok(RequestIntake::Recorded {
                request_id: kept.id.clone(),
            });
        }
        if !message.starts {
            return Ok(RequestIntake::NoSuchRequest);
        }
        let id = format!("request-{}", requests.len() + 1);
        requests.push(Kept {
            id: id.clone(),
            thread: message.thread_key.clone(),
            messages: vec![message],
            open: true,
            definition: None,
            approved_by: None,
        });
        Ok(RequestIntake::Recorded { request_id: id })
    }

    async fn open_threads(&self) -> Vec<OpenRequestThread> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .filter(|kept| kept.open)
            .map(|kept| {
                let last = kept.messages.last().unwrap();
                OpenRequestThread {
                    request_id: kept.id.clone(),
                    project_id: last.project_id.clone(),
                    channel_id: last.channel_id.clone(),
                    thread_key: kept.thread.clone(),
                    newest_message_key: last.message_key.clone(),
                }
            })
            .collect()
    }

    async fn approve(
        &self,
        request_id: &str,
        definition_id: &str,
        person: RequestPerson,
    ) -> Result<RequestChange, NotRecorded> {
        let mut requests = self.requests.lock().unwrap();
        let kept = requests
            .iter_mut()
            .find(|kept| kept.id == request_id)
            .unwrap();
        if kept.definition.is_none() {
            return Ok(RequestChange::Refused(RequestRefusal::NotOpen));
        }
        if kept.definition.as_deref() != Some(definition_id) {
            return Ok(RequestChange::Refused(RequestRefusal::DefinitionReplaced));
        }
        kept.open = false;
        let by = person.name.clone();
        kept.approved_by = Some(person);
        let thread = kept.thread.clone();
        drop(requests);
        self.post("approved", &thread, PostContent::Approved { by });
        Ok(RequestChange::Made)
    }

    async fn due_posts(&self, now: u64) -> Vec<ThreadPost> {
        let posts = self.posts.lock().unwrap();
        let mut threads = std::collections::HashSet::new();
        posts
            .iter()
            .filter(|(post, at)| threads.insert(post.thread_key.clone()) && *at <= now)
            .map(|(post, _)| post.clone())
            .collect()
    }

    async fn delivered(&self, post_id: &str, message_key: &str) -> Result<(), NotRecorded> {
        self.posts
            .lock()
            .unwrap()
            .retain(|(post, _)| post.id != post_id);
        let mut delivered = self.delivered.lock().unwrap();
        delivered.push((post_id.into(), message_key.into()));
        Ok(())
    }

    async fn failed(&self, post_id: &str, retry: RequestPostRetry) -> Result<(), NotRecorded> {
        let mut posts = self.posts.lock().unwrap();
        match retry {
            RequestPostRetry::At(retry_at) => {
                if let Some((_, at)) = posts.iter_mut().find(|(post, _)| post.id == post_id) {
                    *at = retry_at;
                }
            }
            RequestPostRetry::Never => {
                posts.retain(|(post, _)| post.id != post_id);
                self.given_up.lock().unwrap().push(post_id.into());
            }
        }
        Ok(())
    }
}
