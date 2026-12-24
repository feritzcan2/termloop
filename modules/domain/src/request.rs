//! What a person asked for in words, before anyone writes code. A Product
//! Owner agent asks its questions in the thread the request came from and
//! writes a definition; a person approves it. Everything in a request except
//! its ids is untrusted text of people or of an agent that read a repository.

use serde::{Deserialize, Serialize};

use crate::{RequestBuild, RequestBuildNews, ResumeRef};

/// Open requests of one Project.
pub const REQUESTS_OPEN_MAX: usize = 20;
/// Finished ones kept per Project, the newest.
pub const REQUESTS_FINISHED_MAX: usize = 200;
pub const REQUEST_MESSAGES_MAX: usize = 100;
/// All messages of one request together.
pub const REQUEST_THREAD_MAX_BYTES: usize = 128 * 1_024;
/// Messages a thread already had when a request started in it, the newest.
pub const REQUEST_EARLIER_MAX: usize = 50;
/// Those together. The rest of the thread's room is for the conversation.
pub const REQUEST_EARLIER_MAX_BYTES: usize = 64 * 1_024;
pub const REQUEST_TEXT_MAX_BYTES: usize = 8 * 1_024;
pub const REQUEST_QUESTIONS_MAX: usize = 3;
/// One question, acceptance criterion, or thing out of scope.
pub const REQUEST_LINE_MAX_BYTES: usize = 600;
pub const REQUEST_TITLE_MAX_CHARS: usize = 160;
pub const REQUEST_SECTION_MAX_BYTES: usize = 4 * 1_024;
pub const REQUEST_CRITERIA_MAX: usize = 12;
/// How often one turn may correct an answer the daemon refused.
pub const REQUEST_CORRECTIONS_MAX: u8 = 2;
/// Turns of all Projects that run at once. The others wait.
pub const REQUEST_RUNNING_MAX: usize = 2;
/// Answers one provider conversation gives before a new one takes over.
pub const REQUEST_CONVERSATION_TURNS_MAX: u32 = 20;
/// How long after its end a request can still be continued.
pub const REQUEST_CONVERSATION_KEPT_MS: u64 = 14 * 24 * 60 * 60 * 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestPersonKind {
    Slack,
    /// Someone at the dashboard.
    Admin,
}

/// Named as they were when they acted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestPerson {
    pub kind: RequestPersonKind,
    pub id: String,
    pub name: String,
}

/// Where the thread is. Only the channel that brought it reads the keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestThread {
    pub channel_id: String,
    pub channel_name: String,
    pub thread_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permalink: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestState {
    /// Its turn has not started, or a restart ended it early.
    WaitingForAgent,
    Working,
    WaitingForPerson,
    WaitingForApproval,
    Approved,
    Cancelled,
    /// The last turn ended without an answer. A new message tries again.
    Failed,
}

impl RequestState {
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Approved | Self::Cancelled | Self::Failed)
    }

    /// Nothing changes it any more.
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Approved | Self::Cancelled)
    }

    pub fn is_the_agents(self) -> bool {
        matches!(self, Self::WaitingForAgent | Self::Working)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestFailure {
    /// The Product Owner cannot run on this server.
    AgentUnavailable,
    AgentCouldNotStart,
    /// It never began to work: usually nobody is signed in to its account.
    SignInMissing,
    AgentStopped,
    /// It ended without an answer, or with none that passes the rules.
    NoAnswer,
    TimedOut,
    ServerRestarted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RequestAuthor {
    Person { person: RequestPerson },
    Agent { name: String },
}

/// What became of a message TermLoop itself posts to the thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestDelivery {
    Waiting,
    Delivered,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestMessage {
    pub id: String,
    pub author: RequestAuthor,
    /// Empty when a person only mentioned the bot.
    pub text: String,
    /// It stood in the thread before anyone asked the agent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub before_the_request: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<String>,
    /// The definition that came with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition_id: Option<String>,
    pub sent_at_epoch_ms: u64,
    /// Absent for one that came from the thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<RequestDelivery>,
    /// The agent's earlier conversation could not be continued: this answer
    /// comes from a new one that read the thread.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub started_over: bool,
    /// Its key in the channel, by which the same one is never taken twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_key: Option<String>,
}

impl RequestMessage {
    pub fn is_from_a_person(&self) -> bool {
        matches!(self.author, RequestAuthor::Person { .. })
    }

    fn bytes(&self) -> usize {
        self.text.len() + self.questions.iter().map(String::len).sum::<usize>()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestDefinitionState {
    /// What is wanted, as far as anyone knows. It can be approved only while
    /// its request waits for that: not during a turn that may replace it, nor
    /// after one that failed.
    Open,
    Approved,
    /// A change was asked for, or the agent asked again or sent another one.
    /// It can never be approved.
    Replaced,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestDefinition {
    pub id: String,
    pub title: String,
    pub goal: String,
    pub acceptance_criteria: Vec<String>,
    pub out_of_scope: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub state: RequestDefinitionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<RequestPerson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_epoch_ms: Option<u64>,
}

/// The provider's own conversation of the agent. Never leaves the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestConversation {
    pub reference: ResumeRef,
    /// The provider account that holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// The provider finds it only from there.
    pub directory: String,
    /// What the checkout stood at when the agent last read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub turns: u32,
}

/// The turn that waits or works.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestTurn {
    pub id: String,
    pub asked_at_epoch_ms: u64,
    #[serde(default)]
    pub corrections: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RequestPostKind {
    /// A message of the agent, or what an admin wrote at the dashboard.
    #[serde(rename_all = "camelCase")]
    Reply {
        message_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Definition {
        message_id: String,
    },
    Approved,
    Cancelled {
        by: RequestPerson,
    },
    Failed,
    /// Of the work the approval started.
    #[serde(rename_all = "camelCase")]
    Build {
        news: RequestBuildNews,
    },
}

impl RequestPostKind {
    fn message_id(&self) -> Option<&str> {
        match self {
            Self::Reply { message_id } | Self::Definition { message_id } => Some(message_id),
            Self::Approved | Self::Cancelled { .. } | Self::Failed | Self::Build { .. } => None,
        }
    }
}

/// Something the thread is still to be told. They go out in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestPost {
    pub id: String,
    pub kind: RequestPostKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at_epoch_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestRecord {
    pub id: String,
    pub project_id: String,
    pub thread: RequestThread,
    pub title: String,
    pub state: RequestState,
    pub requested_by: RequestPerson,
    pub created_at_epoch_ms: u64,
    pub updated_at_epoch_ms: u64,
    /// Present exactly for a finished one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_epoch_ms: Option<u64>,
    pub messages: Vec<RequestMessage>,
    /// The key of the person's message that came in last.
    pub newest_message_key: String,
    /// How many of the messages the agent answered.
    #[serde(default)]
    pub answered: usize,
    /// The newest one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<RequestDefinition>,
    /// Present exactly while it is the agent's turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<RequestTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<RequestConversation>,
    /// The checkout its agent reads, which stays the same for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<RequestFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub posts: Vec<RequestPost>,
    /// Who builds it once it is approved. Decided when it was made: absent,
    /// the approval is its end whatever its Project does later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<RequestBuild>,
}

/// What an agent answered.
pub struct RequestAnswer {
    pub message: RequestMessage,
    /// Open, and named by the message.
    pub definition: Option<RequestDefinition>,
    /// How many messages the agent had been given.
    pub given: usize,
    pub conversation: Option<RequestConversation>,
}

/// Plain text of several lines within `max` bytes.
pub fn valid_request_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.len() <= max
        && !text
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
}

pub(crate) fn one_line(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max_bytes && !value.chars().any(char::is_control)
}

/// Until a definition names it: nobody said yet what they want.
const UNTITLED: &str = "New request";

/// Keeps the newest that fit, each once and in their order.
fn keep_newest_earlier(earlier: &mut Vec<RequestMessage>, first: &RequestMessage) {
    let mut keys = std::collections::HashSet::from([first.message_key.clone()]);
    let mut bytes = 0;
    let mut kept = 0;
    let mut newest = std::mem::take(earlier)
        .into_iter()
        .rev()
        .filter(|message| message.is_valid() && !message.text.is_empty())
        .filter(|message| keys.insert(message.message_key.clone()))
        .take_while(|message| {
            bytes += message.bytes();
            kept += 1;
            kept <= REQUEST_EARLIER_MAX && bytes <= REQUEST_EARLIER_MAX_BYTES
        })
        .collect::<Vec<_>>();
    newest.reverse();
    *earlier = newest;
}

/// A title of the first line of `text`.
pub fn request_title(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let line = line
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect::<String>();
    if line.chars().count() <= REQUEST_TITLE_MAX_CHARS {
        return line;
    }
    let mut cut = line
        .chars()
        .take(REQUEST_TITLE_MAX_CHARS - 1)
        .collect::<String>();
    cut.push('…');
    cut
}

impl RequestPerson {
    pub fn is_valid(&self) -> bool {
        one_line(&self.id, 128) && one_line(&self.name, 256)
    }
}

impl RequestThread {
    fn is_valid(&self) -> bool {
        one_line(&self.channel_id, 128)
            && one_line(&self.channel_name, 256)
            && one_line(&self.thread_key, 128)
            && self
                .permalink
                .as_deref()
                .is_none_or(|link| link.starts_with("https://") && one_line(link, 2_048))
    }
}

impl RequestMessage {
    pub fn is_valid(&self) -> bool {
        one_line(&self.id, 128)
            && match &self.author {
                RequestAuthor::Person { person } => {
                    person.is_valid() && self.questions.is_empty() && self.definition_id.is_none()
                }
                RequestAuthor::Agent { name } => one_line(name, 400),
            }
            && ((self.text.is_empty() && self.is_from_a_person())
                || valid_request_text(&self.text, REQUEST_TEXT_MAX_BYTES))
            && self.questions.len() <= REQUEST_QUESTIONS_MAX
            && self
                .questions
                .iter()
                .all(|question| one_line(question, REQUEST_LINE_MAX_BYTES))
            && self
                .definition_id
                .as_deref()
                .is_none_or(|id| one_line(id, 128))
            && self
                .message_key
                .as_deref()
                .is_none_or(|key| one_line(key, 128))
    }
}

impl RequestDefinition {
    pub fn is_valid(&self) -> bool {
        let lines = |lines: &[String]| {
            lines.len() <= REQUEST_CRITERIA_MAX
                && lines
                    .iter()
                    .all(|line| one_line(line, REQUEST_LINE_MAX_BYTES))
        };
        one_line(&self.id, 128)
            && one_line(&self.title, REQUEST_TITLE_MAX_CHARS * 4)
            && self.title.chars().count() <= REQUEST_TITLE_MAX_CHARS
            && valid_request_text(&self.goal, REQUEST_SECTION_MAX_BYTES)
            && !self.acceptance_criteria.is_empty()
            && lines(&self.acceptance_criteria)
            && lines(&self.out_of_scope)
            && self
                .notes
                .as_deref()
                .is_none_or(|notes| valid_request_text(notes, REQUEST_SECTION_MAX_BYTES))
            && self.decided_by.as_ref().is_none_or(RequestPerson::is_valid)
            && (self.state == RequestDefinitionState::Approved) == self.decided_by.is_some()
            && self.decided_by.is_some() == self.decided_at_epoch_ms.is_some()
    }
}

impl RequestRecord {
    /// A request as the message that asks for it opens it, after what stood
    /// in its thread already.
    pub fn new(
        id: String,
        project_id: String,
        thread: RequestThread,
        requested_by: RequestPerson,
        first: RequestMessage,
        mut earlier: Vec<RequestMessage>,
        turn_id: String,
    ) -> Self {
        let now = first.sent_at_epoch_ms;
        keep_newest_earlier(&mut earlier, &first);
        let title = std::iter::once(&first)
            .chain(&earlier)
            .find(|message| !message.text.is_empty())
            .map_or_else(
                || UNTITLED.to_owned(),
                |message| request_title(&message.text),
            );
        let newest_message_key = first.message_key.clone().unwrap_or_default();
        earlier.push(first);
        Self {
            id,
            project_id,
            thread,
            title,
            state: RequestState::WaitingForAgent,
            requested_by,
            created_at_epoch_ms: now,
            updated_at_epoch_ms: now,
            finished_at_epoch_ms: None,
            newest_message_key,
            messages: earlier,
            answered: 0,
            definition: None,
            turn: Some(RequestTurn::new(turn_id, now)),
            conversation: None,
            workspace: None,
            failure: None,
            detail: None,
            posts: Vec::new(),
            build: None,
        }
    }

    pub fn knows_message(&self, key: &str) -> bool {
        self.messages
            .iter()
            .any(|message| message.message_key.as_deref() == Some(key))
    }

    /// Whether one more message of a person fits, with the answers to come:
    /// one that is being written, and the one it gets.
    pub fn has_room_for(&self, text: &str) -> bool {
        let answers = 1 + usize::from(self.state == RequestState::Working);
        self.messages.len() + 1 + answers <= REQUEST_MESSAGES_MAX
            && self
                .messages
                .iter()
                .map(RequestMessage::bytes)
                .sum::<usize>()
                + text.len()
                + answers * 2 * REQUEST_TEXT_MAX_BYTES
                <= REQUEST_THREAD_MAX_BYTES
    }

    /// Takes a person's message. The agent answers it next, together with
    /// whatever else came in, and its answer decides whether an open
    /// definition still stands. The caller has checked that the request is
    /// not closed and has room.
    pub fn hear(&mut self, message: RequestMessage, turn_id: String) {
        let now = message.sent_at_epoch_ms;
        if let Some(key) = &message.message_key {
            self.newest_message_key.clone_from(key);
        }
        self.messages.push(message);
        self.ask(turn_id, now);
    }

    /// Gives a request that is not the agent's back to it.
    pub fn ask(&mut self, turn_id: String, now: u64) {
        self.updated_at_epoch_ms = now;
        if self.state.is_the_agents() {
            return;
        }
        self.state = RequestState::WaitingForAgent;
        self.turn = Some(RequestTurn::new(turn_id, now));
        self.failure = None;
        self.detail = None;
        self.finished_at_epoch_ms = None;
        self.posts
            .retain(|post| post.kind != RequestPostKind::Failed);
    }

    /// Its approval would name something nobody stands behind any more, so
    /// one the thread has not seen yet is not shown there at all.
    pub fn replace_definition(&mut self) {
        let Some(definition) = self
            .definition
            .as_mut()
            .filter(|definition| definition.state == RequestDefinitionState::Open)
        else {
            return;
        };
        definition.state = RequestDefinitionState::Replaced;
        let unseen = self
            .posts
            .iter()
            .filter(|post| matches!(post.kind, RequestPostKind::Definition { .. }))
            .filter_map(|post| post.kind.message_id().map(str::to_owned))
            .collect::<Vec<_>>();
        self.posts
            .retain(|post| !matches!(post.kind, RequestPostKind::Definition { .. }));
        for message in &mut self.messages {
            if unseen.contains(&message.id) {
                message.delivery = None;
            }
        }
    }

    /// The people's messages the agent has not answered.
    pub fn unanswered(&self) -> impl Iterator<Item = &RequestMessage> {
        self.messages
            .iter()
            .skip(self.answered)
            .filter(|message| message.is_from_a_person())
    }

    /// The definition nobody replaced or decided on yet.
    pub fn open_definition(&self) -> Option<&RequestDefinition> {
        self.definition
            .as_ref()
            .filter(|definition| definition.state == RequestDefinitionState::Open)
    }

    /// Whether a message of the agent left the definition before it as it is,
    /// so that people can approve that one now.
    pub fn leaves_definition_standing(&self, message: &RequestMessage) -> bool {
        let position =
            |wanted: &dyn Fn(&RequestMessage) -> bool| self.messages.iter().position(wanted);
        self.state == RequestState::WaitingForApproval
            && !message.is_from_a_person()
            && message.definition_id.is_none()
            && self.open_definition().is_some_and(|definition| {
                position(&|known| known.definition_id.as_ref() == Some(&definition.id))
                    < position(&|known| known.id == message.id)
            })
    }

    /// Ends the turn with the agent's answer. One that asks nothing leaves an
    /// open definition standing; a question or another definition replaces
    /// it. Messages the agent was not given start the next turn at once.
    pub fn take_answer(&mut self, answer: RequestAnswer, post_id: String, turn_id: String) {
        let now = answer.message.sent_at_epoch_ms;
        let message_id = answer.message.id.clone();
        if answer.definition.is_some() || !answer.message.questions.is_empty() {
            self.replace_definition();
        }
        self.messages.push(answer.message);
        self.answered = answer.given;
        self.conversation = answer.conversation;
        self.turn = None;
        self.updated_at_epoch_ms = now;
        let kind = match answer.definition {
            Some(definition) => {
                self.title.clone_from(&definition.title);
                self.definition = Some(definition);
                self.state = RequestState::WaitingForApproval;
                RequestPostKind::Definition { message_id }
            }
            None => {
                self.state = if self.open_definition().is_some() {
                    RequestState::WaitingForApproval
                } else {
                    RequestState::WaitingForPerson
                };
                RequestPostKind::Reply { message_id }
            }
        };
        self.post(post_id, kind);
        if self.unanswered().next().is_some() {
            self.ask(turn_id, now);
        }
    }

    pub fn fail(
        &mut self,
        failure: RequestFailure,
        detail: Option<String>,
        post_id: String,
        now: u64,
    ) {
        self.finish(RequestState::Failed, now);
        self.failure = Some(failure);
        self.detail = detail;
        self.post(post_id, RequestPostKind::Failed);
    }

    /// Approves the open definition.
    pub fn approve(&mut self, by: RequestPerson, post_id: String, now: u64) {
        if let Some(definition) = &mut self.definition {
            definition.state = RequestDefinitionState::Approved;
            definition.decided_by = Some(by);
            definition.decided_at_epoch_ms = Some(now);
        }
        self.finish(RequestState::Approved, now);
        self.post(post_id, RequestPostKind::Approved);
    }

    /// The build of an approved request that is not over, one that has not
    /// started included.
    pub fn open_build(&self) -> Option<&RequestBuild> {
        self.build
            .as_ref()
            .filter(|build| self.state == RequestState::Approved && !build.is_over())
    }

    /// Tells the thread what became of the build. That it waits is no news
    /// any more once something else happened.
    pub fn tell_of_build(&mut self, news: RequestBuildNews, post_id: String, now: u64) {
        self.updated_at_epoch_ms = now;
        self.posts.retain(|post| {
            !matches!(
                post.kind,
                RequestPostKind::Build {
                    news: RequestBuildNews::Waits { .. }
                }
            )
        });
        self.post(post_id, RequestPostKind::Build { news });
    }

    pub fn cancel(&mut self, by: RequestPerson, post_id: String, now: u64) {
        self.replace_definition();
        self.failure = None;
        self.detail = None;
        self.finish(RequestState::Cancelled, now);
        self.post(post_id, RequestPostKind::Cancelled { by });
    }

    fn finish(&mut self, state: RequestState, now: u64) {
        self.state = state;
        self.turn = None;
        self.updated_at_epoch_ms = now;
        self.finished_at_epoch_ms = Some(now);
    }

    pub fn post(&mut self, id: String, kind: RequestPostKind) {
        if let Some(message) = kind
            .message_id()
            .and_then(|id| self.messages.iter_mut().find(|message| message.id == id))
        {
            message.delivery = Some(RequestDelivery::Waiting);
        }
        self.posts.push(RequestPost {
            id,
            kind,
            retry_at_epoch_ms: None,
        });
    }

    /// Takes a post out of the line: it is in the thread, under the given
    /// key, or never will be. Returns whether it was still in it.
    pub fn settle_post(&mut self, post_id: &str, delivered_as: Option<String>) -> bool {
        let Some(at) = self.posts.iter().position(|post| post.id == post_id) else {
            return false;
        };
        let post = self.posts.remove(at);
        if let Some(message) = post
            .kind
            .message_id()
            .and_then(|id| self.messages.iter_mut().find(|message| message.id == id))
        {
            message.delivery = Some(if delivered_as.is_some() {
                RequestDelivery::Delivered
            } else {
                RequestDelivery::Failed
            });
            message.message_key = delivered_as.or(message.message_key.take());
        }
        true
    }

    /// Whether its conversation was kept long enough.
    pub fn conversation_is_over(&self, now: u64) -> bool {
        self.conversation.is_some()
            && self
                .finished_at_epoch_ms
                .is_some_and(|at| now >= at.saturating_add(REQUEST_CONVERSATION_KEPT_MS))
    }

    pub fn is_valid(&self) -> bool {
        use RequestDefinitionState as Definition;
        let definition = self.definition.as_ref().map(|definition| definition.state);
        [&self.id, &self.project_id, &self.newest_message_key]
            .into_iter()
            .all(|value| one_line(value, 256))
            && self.thread.is_valid()
            && one_line(&self.title, REQUEST_TITLE_MAX_CHARS * 4)
            && self.requested_by.is_valid()
            && (1..=REQUEST_MESSAGES_MAX).contains(&self.messages.len())
            && self.messages.iter().enumerate().all(|(index, message)| {
                message.is_valid()
                    && !self.messages[..index]
                        .iter()
                        .any(|earlier| earlier.id == message.id)
            })
            && self.answered <= self.messages.len()
            && self
                .definition
                .as_ref()
                .is_none_or(RequestDefinition::is_valid)
            && match self.state {
                RequestState::WaitingForApproval => definition == Some(Definition::Open),
                RequestState::WaitingForPerson
                | RequestState::Approved
                | RequestState::Cancelled => definition != Some(Definition::Open),
                RequestState::WaitingForAgent | RequestState::Working | RequestState::Failed => {
                    true
                }
            }
            && (definition == Some(Definition::Approved)) == (self.state == RequestState::Approved)
            && self.turn.is_some() == self.state.is_the_agents()
            && self.turn.as_ref().is_none_or(|turn| {
                one_line(&turn.id, 128) && turn.corrections <= REQUEST_CORRECTIONS_MAX
            })
            && self.finished_at_epoch_ms.is_some() == self.state.is_finished()
            && self.failure.is_some() == (self.state == RequestState::Failed)
            && self
                .detail
                .as_deref()
                .is_none_or(|detail| one_line(detail, 1_000))
            && self
                .conversation
                .as_ref()
                .is_none_or(|conversation| conversation.reference.validate())
            && self.build.as_ref().is_none_or(|build| {
                build.is_valid() && (build.work.is_none() || self.state == RequestState::Approved)
            })
            && self.posts.iter().all(|post| {
                one_line(&post.id, 128)
                    && post
                        .kind
                        .message_id()
                        .is_none_or(|id| self.messages.iter().any(|message| message.id == id))
            })
    }
}

impl RequestTurn {
    fn new(id: String, now: u64) -> Self {
        Self {
            id,
            asked_at_epoch_ms: now,
            corrections: 0,
        }
    }
}

#[cfg(test)]
mod tests;
