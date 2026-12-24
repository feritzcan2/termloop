//! What a message or a click in Slack leads to. Only a human full member of
//! the workspace, in a linked channel, causes anything; everything else is
//! dropped at once and neither kept nor logged.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;
use termloop_core::slack::{
    PostContent, SLACK_MISSED_MAX_MS, SlackChoice, SlackClick, SlackEvent, SlackFailure, SlackLink,
    SlackPerson, SlackPost, SlackSession, plain_message, slack_ts_epoch_ms, slack_ts_micros,
};
use termloop_core::{
    EarlierRequestMessage, IncomingRequestMessage, OpenRequestThread, RequestChange, RequestIntake,
    RequestPerson, RequestPersonKind, RequestRefusal,
};
use tokio::time::sleep;

use super::Slack;
use super::delivery::post_once;
use super::listening::Later;
use super::requests::Requests;

/// Threads per channel that are searched for a missed mention.
const MISSED_THREADS_MAX: usize = 20;
const EARLIER_MESSAGES_MAX: usize = 50;
const EARLIER_ATTEMPTS: usize = 3;
const EARLIER_WAIT_MAX: Duration = Duration::from_secs(5);
/// Slack lets people write far more than an idea needs.
const TEXT_MAX_BYTES: usize = 8_000;
const HANDLED_KEPT_MAX: usize = 2_000;

pub(super) const NOT_LINKED: &str = "This channel is not linked to a TermLoop Project. An admin can link it on the TermLoop dashboard.";
const NO_TEXT: &str = "Write your idea in words together with the mention.";
const CLOSED: &str =
    "This request is closed. Mention me in a new message in the channel to start another one.";
const TOO_MANY: &str =
    "This Project has too many open requests. Try again when some of them are finished.";
const NO_AGENT: &str =
    "No agent can take requests right now. Ask an admin to look at the TermLoop dashboard.";
const NOT_OPEN: &str = "This definition is no longer open for approval.";
const NOT_NOW: &str = "This definition cannot be approved right now. If the agent stopped, write in this thread to have it try again.";
const BUSY: &str = "The agent is answering in this thread. Try again after its reply.";
const ADMIN_ONLY: &str = "Only an admin can decide this, on the TermLoop dashboard.";
const FILES: &str = "I cannot read files. Please write in this thread what matters in them.";
pub(super) const EARLIER_UNREAD: &str = "I could not read the earlier messages of this thread. Please write here what matters from them.";

pub(super) struct Listener<'a, R> {
    slack: &'a Slack<R>,
    session: &'a SlackSession,
    /// Messages done with, by channel and `ts`: Slack sends a mention twice,
    /// as a mention and as a message.
    handled: Mutex<VecDeque<(String, String)>>,
}

/// Whether to answer somebody who gets nothing: not when it is about
/// something they wrote a while ago.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Arrival {
    Live,
    Missed,
}

fn cut(mut text: String) -> String {
    if text.len() > TEXT_MAX_BYTES {
        let mut end = TEXT_MAX_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str(" […]");
    }
    text
}

fn author(person: &SlackPerson) -> RequestPerson {
    RequestPerson {
        kind: RequestPersonKind::Slack,
        id: person.id.clone(),
        name: person.name.clone(),
    }
}

/// A failure that waiting does not mend is as good as no answer.
fn unless_passing(failure: SlackFailure) -> Result<(), Later> {
    match failure {
        SlackFailure::ChannelClosed | SlackFailure::NotFound | SlackFailure::Refused => Ok(()),
        failure => Err(failure.into()),
    }
}

impl<'a, R: Requests> Listener<'a, R> {
    pub(super) fn new(slack: &'a Slack<R>, session: &'a SlackSession) -> Self {
        Self {
            slack,
            session,
            handled: Mutex::default(),
        }
    }

    fn bot(&self) -> &str {
        &self.session.workspace.bot_user_id
    }

    pub(super) async fn envelope(&self, kind: String, payload: Value) -> Result<(), Later> {
        match SlackEvent::of_envelope(&kind, &payload) {
            SlackEvent::Message { channel, post } => {
                self.message(&channel, &post, Arrival::Live).await
            }
            SlackEvent::Click(click) => self.click(&click).await,
            SlackEvent::Nothing => Ok(()),
        }
    }

    fn is_handled(&self, channel: &str, ts: &str) -> bool {
        self.handled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(known, at)| known == channel && at == ts)
    }

    fn set_handled(&self, channel: &str, ts: &str) {
        let mut handled = self.handled.lock().unwrap_or_else(PoisonError::into_inner);
        if handled.len() >= HANDLED_KEPT_MAX {
            handled.pop_front();
        }
        handled.push_back((channel.to_owned(), ts.to_owned()));
    }

    /// The person, unless they may not cause anything here.
    async fn member(&self, id: &str) -> Result<Option<SlackPerson>, Later> {
        match self.slack.connection.person(self.session, id).await {
            Ok(person) => Ok(Some(person).filter(|person| person.full_member)),
            Err(failure) => unless_passing(failure).map(|()| None),
        }
    }

    /// Who wrote it, when that was a person and not the bot itself.
    fn writer<'p>(&self, post: &'p SlackPost) -> Option<&'p str> {
        post.user
            .as_deref()
            .filter(|user| post.by_person && *user != self.bot())
    }

    /// A line only that person sees. Worth no second try.
    async fn whisper(&self, channel: &str, thread: Option<&str>, person: &str, line: &str) {
        let api = self.slack.connection.api();
        let _ = api
            .whisper(&self.session.keys, channel, thread, person, line)
            .await;
    }

    /// Something the whole thread is told once, however often it comes up.
    async fn note(&self, channel: &str, thread: &str, id: &str, line: String) {
        let content = PostContent::Notice(line);
        let place = (channel, thread);
        let _ = post_once(self.slack, self.session, place, id, &content, None).await;
    }

    async fn message(
        &self,
        channel: &str,
        post: &SlackPost,
        arrival: Arrival,
    ) -> Result<(), Later> {
        let Some(user) = self.writer(post) else {
            return Ok(());
        };
        let mention = post.mentions(self.bot());
        let thread = post.thread_key();
        let whisper_in = post.is_reply().then_some(thread);
        let handled = self.is_handled(channel, &post.ts);
        let Some(link) = self.slack.link(self.session, channel).await else {
            if mention && arrival == Arrival::Live && !handled {
                if self.member(user).await?.is_some() {
                    self.whisper(channel, whisper_in, user, NOT_LINKED).await;
                }
                self.set_handled(channel, &post.ts);
            }
            return Ok(());
        };
        let known = self
            .slack
            .requests
            .open_threads()
            .await
            .into_iter()
            .find(|open| open.channel_id == channel && open.thread_key == thread);
        // A mention may come first without its files, then with them. What was
        // answered with a no stays that way, however often it is found.
        if (!mention && known.is_none())
            || (handled && !post.has_files)
            || link.has_turned_down(&post.ts)
        {
            return Ok(());
        }
        let Some(person) = self.member(user).await? else {
            return Ok(());
        };
        let mut request = known.as_ref().map(|open| open.request_id.clone());
        if !handled {
            let text = cut(plain_message(&post.text, self.bot()));
            let mut turned_down = false;
            let intake = if text.is_empty() && !mention {
                None
            } else {
                self.receive(&link, post, &person, text, mention, known.as_ref())
                    .await?
            };
            let answer = match intake {
                None => request.is_none().then_some(NO_TEXT),
                Some(intake) => match intake {
                    RequestIntake::Recorded { request_id } => {
                        request = Some(request_id);
                        None
                    }
                    RequestIntake::Duplicate | RequestIntake::NoSuchRequest => None,
                    no => {
                        turned_down = true;
                        Some(match no {
                            RequestIntake::Closed => CLOSED,
                            RequestIntake::TooManyOpen => TOO_MANY,
                            _ => NO_AGENT,
                        })
                    }
                },
            };
            if turned_down {
                self.slack
                    .core
                    .lock()
                    .await
                    .turn_down_slack_message(
                        self.session,
                        channel,
                        &post.ts,
                        termloop_platform::current_epoch_ms(),
                    )
                    .map_err(|_| Later(None))?;
            }
            if let Some(line) = answer
                && (mention || known.is_some())
                && arrival == Arrival::Live
            {
                self.whisper(channel, whisper_in, user, line).await;
            }
            self.set_handled(channel, &post.ts);
        }
        if post.has_files
            && let Some(request) = request
        {
            let id = format!("files-{request}");
            self.note(channel, thread, &id, FILES.into()).await;
        }
        Ok(())
    }

    /// `None` when there is nothing to ask for: a mention without a word, and
    /// none before it in its thread.
    async fn receive(
        &self,
        link: &SlackLink,
        post: &SlackPost,
        person: &SlackPerson,
        text: String,
        starts: bool,
        known: Option<&OpenRequestThread>,
    ) -> Result<Option<RequestIntake>, Later> {
        let (channel, thread) = (link.channel_id.as_str(), post.thread_key());
        let begins = starts && known.is_none();
        // The envelope is acknowledged only after this. When that is too late
        // for Slack it sends the mention again, which is a duplicate by then.
        let earlier = if begins && post.is_reply() {
            self.earlier_messages(channel, post).await
        } else {
            Some(Vec::new())
        };
        if begins && text.is_empty() && earlier.as_ref().is_none_or(Vec::is_empty) {
            return Ok(None);
        }
        let permalink = if begins {
            let api = self.slack.connection.api();
            let link = api.permalink(&self.session.keys, channel, &post.ts).await;
            link.ok().flatten()
        } else {
            None
        };
        let unread = earlier.is_none();
        let intake = self
            .slack
            .requests
            .receive(IncomingRequestMessage {
                project_id: link.project_id.clone(),
                channel_id: channel.to_owned(),
                channel_name: link.channel_name.clone(),
                thread_key: thread.to_owned(),
                message_key: post.ts.clone(),
                permalink,
                person: author(person),
                text,
                starts,
                earlier: earlier.unwrap_or_default(),
            })
            .await
            .map_err(|_| Later(None))?;
        if unread && let RequestIntake::Recorded { request_id } = &intake {
            let id = format!("earlier-{request_id}");
            self.note(channel, thread, &id, EARLIER_UNREAD.into()).await;
        }
        Ok(Some(intake))
    }

    /// What people wrote in the thread before `mention`, oldest first; `None`
    /// when it cannot be read.
    async fn earlier_messages(
        &self,
        channel: &str,
        mention: &SlackPost,
    ) -> Option<Vec<EarlierRequestMessage>> {
        for attempt in 1..=EARLIER_ATTEMPTS {
            let failure = match self.read_earlier(channel, mention).await {
                Ok(earlier) => return Some(earlier),
                Err(failure) => failure,
            };
            if !failure.is_passing() || attempt == EARLIER_ATTEMPTS {
                break;
            }
            let wait = match failure {
                SlackFailure::RateLimited { retry_after } => retry_after,
                _ => self.slack.pace.retry_first,
            };
            sleep(wait.min(EARLIER_WAIT_MAX)).await;
        }
        None
    }

    async fn read_earlier(
        &self,
        channel: &str,
        mention: &SlackPost,
    ) -> Result<Vec<EarlierRequestMessage>, SlackFailure> {
        let connection = &self.slack.connection;
        let (posts, whole) = connection
            .api()
            .thread(&self.session.keys, channel, mention.thread_key(), None)
            .await?;
        // Slack answers the oldest first, so the newest would be missing.
        if !whole {
            return Err(SlackFailure::Refused);
        }
        let mut earlier = Vec::new();
        for post in posts
            .iter()
            .rev()
            .filter(|post| slack_ts_micros(&post.ts) < slack_ts_micros(&mention.ts))
        {
            if earlier.len() >= EARLIER_MESSAGES_MAX {
                break;
            }
            let Some(user) = self.writer(post) else {
                continue;
            };
            let text = cut(plain_message(&post.text, self.bot()));
            if text.is_empty() {
                continue;
            }
            let person = connection.person(self.session, user).await?;
            if person.full_member {
                earlier.push(EarlierRequestMessage {
                    message_key: post.ts.clone(),
                    person: author(&person),
                    text,
                    sent_at_epoch_ms: slack_ts_epoch_ms(&post.ts).unwrap_or(0),
                });
            }
        }
        earlier.reverse();
        Ok(earlier)
    }

    async fn click(&self, click: &SlackClick) -> Result<(), Later> {
        let channel = click.channel.as_str();
        let Some(person) = self.member(&click.user).await? else {
            return Ok(());
        };
        let open = self
            .slack
            .requests
            .open_threads()
            .await
            .into_iter()
            .find(|open| open.request_id == click.request_id && open.channel_id == channel);
        // Read last: who may approve is what an admin says at this moment.
        let Some(link) = self.slack.link(self.session, channel).await else {
            return Ok(());
        };
        let Some(open) = open.filter(|open| open.project_id == link.project_id) else {
            self.whisper(channel, None, &person.id, NOT_OPEN).await;
            return Ok(());
        };
        let thread = open.thread_key.as_str();
        if !link.may_approve(&person.id) {
            let names: Vec<_> = link
                .approvers
                .iter()
                .map(|person| person.name.as_str())
                .collect();
            let line = if names.is_empty() {
                ADMIN_ONLY.to_owned()
            } else {
                format!("Only these people can decide this: {}.", names.join(", "))
            };
            self.whisper(channel, Some(thread), &person.id, &line).await;
            return Ok(());
        }
        if click.choice == SlackChoice::Change {
            let line = format!(
                "{}, what should be different? Please write it in this thread.",
                person.name
            );
            let id = format!("change-{}", click.definition_id);
            self.note(channel, thread, &id, line).await;
            return Ok(());
        }
        let outcome = self
            .slack
            .requests
            .approve(&click.request_id, &click.definition_id, author(&person))
            .await
            .map_err(|_| Later(None))?;
        let line = match outcome {
            RequestChange::Made => return Ok(()),
            RequestChange::Refused(refusal) => match refusal {
                RequestRefusal::NotOpen => NOT_NOW,
                RequestRefusal::DefinitionReplaced => NOT_OPEN,
                RequestRefusal::Busy => BUSY,
                RequestRefusal::AgentUnavailable => NO_AGENT,
            },
        };
        self.whisper(channel, Some(thread), &person.id, line).await;
        Ok(())
    }

    /// Reads what was written while nobody listened: every answer in an open
    /// request's thread, and the mentions of the last day.
    pub(super) async fn catch_up(&self) -> Result<(), Later> {
        let api = self.slack.connection.api();
        let links = self.slack.links(self.session).await;
        let open = self.slack.requests.open_threads().await;
        for thread in &open {
            if !links
                .iter()
                .any(|link| link.channel_id == thread.channel_id)
            {
                continue;
            }
            let read = api
                .thread(
                    &self.session.keys,
                    &thread.channel_id,
                    &thread.thread_key,
                    Some(&thread.newest_message_key),
                )
                .await;
            match read {
                Ok((posts, _)) => self.missed(&thread.channel_id, &posts).await?,
                Err(failure) => unless_passing(failure)?,
            }
        }
        let day_ago = termloop_platform::current_epoch_ms().saturating_sub(SLACK_MISSED_MAX_MS);
        for link in &links {
            let channel = link.channel_id.as_str();
            let posts = match api.newest_messages(&self.session.keys, channel).await {
                Ok(posts) => posts,
                Err(failure) => {
                    if failure == SlackFailure::ChannelClosed {
                        self.slack.set_in_channel(self.session, channel, false);
                    }
                    unless_passing(failure)?;
                    continue;
                }
            };
            self.slack.set_in_channel(self.session, channel, true);
            // What was said before the channel was linked starts nothing.
            let since = day_ago.max(link.linked_at_epoch_ms);
            let is_new = |ts: &str| slack_ts_epoch_ms(ts).is_some_and(|at| at > since);
            let oldest = format!("{}.{:03}999", since / 1_000, since % 1_000);
            let mut threads = 0;
            for post in &posts {
                // Read above, from its newest answer on. What was said in it
                // before the request began is no answer.
                if open
                    .iter()
                    .any(|open| open.channel_id == channel && open.thread_key == post.ts)
                {
                    continue;
                }
                if is_new(&post.ts) {
                    self.missed(channel, std::slice::from_ref(post)).await?;
                }
                let answered = post.latest_reply.as_deref().is_some_and(is_new);
                if !answered || threads >= MISSED_THREADS_MAX {
                    continue;
                }
                threads += 1;
                match api
                    .thread(&self.session.keys, channel, &post.ts, Some(&oldest))
                    .await
                {
                    Ok((replies, _)) => self.missed(channel, &replies).await?,
                    Err(failure) => unless_passing(failure)?,
                }
            }
        }
        Ok(())
    }

    async fn missed(&self, channel: &str, posts: &[SlackPost]) -> Result<(), Later> {
        for post in posts {
            self.message(channel, post, Arrival::Missed).await?;
        }
        Ok(())
    }
}
