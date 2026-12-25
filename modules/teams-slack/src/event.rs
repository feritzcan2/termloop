//! What a message or a click says, out of the many shapes Slack sends.

use serde_json::{Value, json};

pub(super) const MARK_EVENT: &str = "termloop_post";
pub(super) const ACTION_APPROVE: &str = "termloop_approve";
pub(super) const ACTION_CHANGE: &str = "termloop_change";

/// TermLoop's own note on a message it sent, kept by Slack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostMark {
    pub post_id: String,
    /// A long post is several messages, counted from 0.
    pub part: usize,
    /// The definition the message shows with its buttons.
    pub definition_id: Option<String>,
}

impl PostMark {
    pub(super) fn to_metadata(&self) -> Value {
        let mut payload = json!({ "post_id": self.post_id, "part": self.part });
        if let Some(definition) = &self.definition_id {
            payload["definition_id"] = definition.as_str().into();
        }
        json!({ "event_type": MARK_EVENT, "event_payload": payload })
    }

    fn from_metadata(metadata: &Value) -> Option<Self> {
        if metadata["event_type"] != MARK_EVENT {
            return None;
        }
        let payload = &metadata["event_payload"];
        Some(Self {
            post_id: payload["post_id"].as_str()?.to_owned(),
            part: usize::try_from(payload["part"].as_u64()?).ok()?,
            definition_id: payload["definition_id"].as_str().map(str::to_owned),
        })
    }
}

/// One message in a channel. `Debug` shows nothing anybody wrote.
#[derive(Clone)]
pub struct SlackPost {
    /// Slack's name for the message within its channel, and its time.
    pub ts: String,
    pub thread_ts: Option<String>,
    pub user: Option<String>,
    pub text: String,
    pub has_files: bool,
    /// Written by somebody, not by an App, and not a notice such as "joined"
    /// or "edited".
    pub by_person: bool,
    /// Whoever sent it can write one, so it counts only on the bot's own.
    pub mark: Option<PostMark>,
    pub blocks: Value,
    pub latest_reply: Option<String>,
}

impl std::fmt::Debug for SlackPost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SlackPost")
            .field("ts", &self.ts)
            .finish_non_exhaustive()
    }
}

impl SlackPost {
    pub(super) fn parse(message: &Value) -> Option<Self> {
        let text_of = |name: &str| message[name].as_str().map(str::to_owned);
        let ts = text_of("ts").filter(|ts| slack_ts_micros(ts).is_some())?;
        let plain = match message["subtype"].as_str() {
            None => true,
            Some(subtype) => matches!(subtype, "file_share" | "thread_broadcast"),
        };
        Some(Self {
            thread_ts: text_of("thread_ts").filter(|ts| slack_ts_micros(ts).is_some()),
            by_person: plain
                && message["user"].is_string()
                && message["bot_id"].is_null()
                && message["app_id"].is_null()
                && message["hidden"] != true,
            user: text_of("user"),
            text: text_of("text").unwrap_or_default(),
            has_files: message["files"]
                .as_array()
                .is_some_and(|files| !files.is_empty()),
            mark: PostMark::from_metadata(&message["metadata"]),
            blocks: message["blocks"].clone(),
            latest_reply: text_of("latest_reply"),
            ts,
        })
    }

    pub fn mentions(&self, user_id: &str) -> bool {
        self.text.contains(&format!("<@{user_id}>")) || self.text.contains(&format!("<@{user_id}|"))
    }

    /// The thread it is in, or the one an answer to it would open.
    pub fn thread_key(&self) -> &str {
        self.thread_ts.as_deref().unwrap_or(&self.ts)
    }

    /// Whether it is an answer in a thread, not a thread's first message.
    pub fn is_reply(&self) -> bool {
        self.thread_ts.as_ref().is_some_and(|key| *key != self.ts)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlackChoice {
    Approve,
    Change,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackClick {
    pub choice: SlackChoice,
    pub user: String,
    pub channel: String,
    pub message_ts: String,
    pub request_id: String,
    pub definition_id: String,
}

/// An envelope's meaning; everything TermLoop has no use for is `Nothing`.
#[derive(Debug)]
pub enum SlackEvent {
    Message { channel: String, post: SlackPost },
    Click(SlackClick),
    Nothing,
}

impl SlackEvent {
    pub fn of_envelope(kind: &str, payload: &Value) -> Self {
        match kind {
            "events_api" => message(&payload["event"]),
            "interactive" => click(payload).map(Self::Click),
            _ => None,
        }
        .unwrap_or(Self::Nothing)
    }
}

fn message(event: &Value) -> Option<SlackEvent> {
    if !matches!(event["type"].as_str(), Some("message" | "app_mention")) {
        return None;
    }
    Some(SlackEvent::Message {
        channel: event["channel"].as_str()?.to_owned(),
        post: SlackPost::parse(event)?,
    })
}

fn click(payload: &Value) -> Option<SlackClick> {
    if payload["type"] != "block_actions" {
        return None;
    }
    let action = payload["actions"].as_array()?.first()?;
    let choice = match action["action_id"].as_str()? {
        ACTION_APPROVE => SlackChoice::Approve,
        ACTION_CHANGE => SlackChoice::Change,
        _ => return None,
    };
    let value: Value = serde_json::from_str(action["value"].as_str()?).ok()?;
    let text = |value: &Value| value.as_str().map(str::to_owned);
    Some(SlackClick {
        choice,
        user: text(&payload["user"]["id"])?,
        channel: text(&payload["container"]["channel_id"])?,
        message_ts: text(&payload["container"]["message_ts"])?,
        request_id: text(&value["request"])?,
        definition_id: text(&value["definition"])?,
    })
}

/// `1482960137.003543` as microseconds since 1970: the order of messages.
pub fn slack_ts_micros(ts: &str) -> Option<u64> {
    let (seconds, micros) = ts.split_once('.')?;
    if seconds.len() > 11
        || micros.len() != 6
        || !(seconds.bytes().chain(micros.bytes())).all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    seconds
        .parse::<u64>()
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(micros.parse().ok()?)
}

pub fn slack_ts_epoch_ms(ts: &str) -> Option<u64> {
    slack_ts_micros(ts).map(|micros| micros / 1_000)
}

/// What a person wrote, as plain text: without the mention of `bot_user_id`,
/// with links and names readable.
pub fn plain_message(text: &str, bot_user_id: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        plain.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else {
            rest = &rest[start..];
            break;
        };
        plain.push_str(&reference(&after[..end], bot_user_id));
        rest = &after[end + 1..];
    }
    plain.push_str(rest);
    // Slack writes only these three as entities; `&amp;` goes last, or
    // `&amp;lt;` would turn into a bracket nobody wrote.
    plain
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .trim()
        .to_owned()
}

fn reference(inner: &str, bot_user_id: &str) -> String {
    let (target, label) = match inner.split_once('|') {
        Some((target, label)) => (target, Some(label).filter(|label| !label.is_empty())),
        None => (inner, None),
    };
    if let Some(user) = target.strip_prefix('@') {
        return match label {
            _ if user == bot_user_id => String::new(),
            Some(label) => format!("@{label}"),
            None => "@someone".into(),
        };
    }
    if target.starts_with('#') {
        return format!("#{}", label.unwrap_or("a channel"));
    }
    if let Some(special) = target.strip_prefix('!') {
        return label.map_or_else(
            || format!("@{}", special.split('^').next().unwrap_or_default()),
            str::to_owned,
        );
    }
    match label {
        Some(label) if label != target => format!("{label} ({target})"),
        _ => target.to_owned(),
    }
}
