//! The company's Slack App: where its keys are kept, whether it is
//! connected, and which channels ask for work in which Project.
//!
//! The keys are one private document in the daemon's state directory, apart
//! from the state document. No answer, error, or log ever holds one. Slack is
//! never asked under the core lock.

mod connecting;
mod links;

pub use connecting::{SlackConnect, SlackDisconnect, missing_scopes};
pub use links::{CheckedSlackLink, SlackChannelList, SlackLinkCheck, SlackPeopleList};
pub use termloop_domain::{SLACK_MISSED_MAX_MS, SlackLink};
pub use termloop_providers::slack::{
    DefinitionContent, PostContent, PostMark, SlackApi, SlackChoice, SlackClick, SlackEvent,
    SlackFailure, SlackFrame, SlackKeys, SlackPerson, SlackPost, SlackSocket, SlackSocketEnd,
    SlackWorkspace, plain_message, settled, slack_ts_epoch_ms, slack_ts_micros,
};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use termloop_providers::slack::{SlackChannel, SlackStored, create_app_url};
use tokio::sync::watch;

use crate::{CoreError, CoreRuntime};

/// Under the state directory; its directory and file are private to the
/// daemon's OS user.
pub const SLACK_DIRECTORY: &str = "slack";
const SLACK_FILE: &str = "keys.json";
const DOCUMENT_MAX_BYTES: usize = 64 * 1024;
/// How long what Slack said of a person is believed.
const PERSON_KEPT: Duration = Duration::from_secs(10 * 60);
const PEOPLE_KEPT_MAX: usize = 2_000;
/// How long a list of channels is good for: an admin types a name, letter by
/// letter, and Slack answers 20 lists a minute.
const CHANNELS_KEPT: Duration = Duration::from_secs(30);

/// Why something about Slack was not done. Fixed admin-facing copy; it holds
/// no key and nothing Slack answered but the names of scopes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SlackRefusal {
    #[error("the bot token should start with xoxb-. Copy the whole Bot User OAuth Token")]
    BotTokenMalformed,
    #[error("the app-level token should start with xapp-. Copy the whole token")]
    AppTokenMalformed,
    #[error(
        "Slack does not accept the bot token. Copy the Bot User OAuth Token again from OAuth & Permissions"
    )]
    BotTokenRejected,
    #[error(
        "Slack does not accept the app-level token. Create a new one under Basic Information, App-Level Tokens"
    )]
    AppTokenRejected,
    #[error("the Slack App lacks these bot scopes: {}. Add them and install the App again", .0.join(", "))]
    ScopesMissing(Vec<String>),
    #[error("the app-level token lacks the scope connections:write. Create a new one with it")]
    AppScopeMissing,
    #[error("Slack opened no connection for this App. Switch on Socket Mode in its settings")]
    SocketModeOff,
    #[error("the two tokens belong to different Slack Apps. Copy both from the same App")]
    DifferentApps,
    #[error(
        "this bot token belongs to no single workspace. Install the App in one workspace and use that bot token"
    )]
    NotOneWorkspace,
    #[error("Slack is limiting requests right now; try again in a few minutes")]
    RateLimited,
    #[error("Slack could not be reached from the server; nothing was changed")]
    Unreachable,
    #[error("the server could not store the keys; nothing was changed")]
    StorageFailed,
    #[error("the server could not delete the stored keys")]
    RemoveFailed,
    #[error("Slack is not connected")]
    NotConnected,
    #[error("Slack was connected again or disconnected meanwhile; try again")]
    Changed,
    #[error(
        "the bot does not see this channel. If it is private, invite the bot there, then try again"
    )]
    ChannelNotVisible,
    #[error("this channel is archived. Choose another one")]
    ChannelArchived,
    #[error(
        "Slack does not let the bot join this channel by itself. Invite it there, then try again"
    )]
    JoinRefused,
    #[error("Slack did not say whether the bot joined this channel; it was not linked. Try again")]
    JoinUnclear,
    #[error(
        "Slack does not show who is in this channel while the bot is not. Save the link first, then choose who may approve"
    )]
    PeopleHidden,
    #[error(
        "this channel is shared with another organization, which would read the agent's answers. Choose another one"
    )]
    ChannelShared,
    #[error("this channel belongs to another Project already")]
    ChannelTaken,
    #[error("a Project can have at most 5 channels")]
    TooManyChannels,
    #[error("only full members of the workspace can approve; choose the people again")]
    ApproverNotAllowed,
    #[error("Slack is not available on this server")]
    Unavailable,
}

pub(crate) fn refuse(refusal: SlackRefusal) -> CoreError {
    CoreError::SlackRefused(refusal)
}

/// What Slack says to a request made with keys that were good before.
fn while_connected(failure: SlackFailure) -> SlackRefusal {
    match failure {
        SlackFailure::Rejected => SlackRefusal::BotTokenRejected,
        SlackFailure::ScopeMissing(scope) => {
            SlackRefusal::ScopesMissing(vec![scope.unwrap_or_else(|| "unknown".into())])
        }
        SlackFailure::RateLimited { .. } => SlackRefusal::RateLimited,
        SlackFailure::ChannelClosed | SlackFailure::NotFound => SlackRefusal::ChannelNotVisible,
        SlackFailure::Unreachable | SlackFailure::Unclear | SlackFailure::Refused => {
            SlackRefusal::Unreachable
        }
    }
}

/// The document exists but could not be read or written. Deliberately says
/// nothing about its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the stored Slack keys could not be read or written")]
pub struct SlackStoreError;

/// Reads and writes the stored keys. Blocking file access.
#[derive(Debug, Clone)]
struct SlackKeyStore {
    directory: PathBuf,
}

impl SlackKeyStore {
    fn file(&self) -> PathBuf {
        self.directory.join(SLACK_FILE)
    }

    fn load(&self) -> Result<Option<SlackStored>, SlackStoreError> {
        let bytes =
            termloop_platform::read_bounded_file_if_present(&self.file(), DOCUMENT_MAX_BYTES)
                .map_err(|_| SlackStoreError)?
                .map(zeroize::Zeroizing::new);
        match bytes {
            None => Ok(None),
            Some(bytes) => SlackStored::from_private_document(&bytes)
                .map(Some)
                .ok_or(SlackStoreError),
        }
    }

    fn save(&self, stored: &SlackStored) -> Result<(), SlackStoreError> {
        let document = stored.to_private_document().ok_or(SlackStoreError)?;
        termloop_platform::ensure_private_directory(&self.directory)
            .and_then(|()| termloop_platform::atomic_replace_private_file(&self.file(), &document))
            .map_err(|_| SlackStoreError)
    }

    fn remove(&self) -> Result<(), SlackStoreError> {
        termloop_platform::remove_file_if_present(&self.file())
            .map(|_| ())
            .map_err(|_| SlackStoreError)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlackDown {
    TokenRejected,
    ScopesMissing(Vec<String>),
    Unreachable,
    RateLimited,
}

/// Whether Slack's events reach this server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlackLine {
    Connecting,
    Connected,
    Down(SlackDown),
}

/// One connected workspace, for as long as nobody changes the connection.
#[derive(Debug, Clone)]
pub struct SlackSession {
    pub keys: SlackKeys,
    pub workspace: SlackWorkspace,
    generation: u64,
}

struct Live {
    session: Option<SlackSession>,
    unreadable: bool,
    line: SlackLine,
    people: HashMap<String, (Instant, SlackPerson)>,
    /// Linked channels Slack said the bot is not in.
    closed_channels: HashSet<String>,
    channels: Option<(Instant, KnownChannels)>,
}

/// The channels, and whether there are more.
type KnownChannels = Arc<(Vec<SlackChannel>, bool)>;

struct Shared {
    live: Mutex<Live>,
    store: Mutex<Option<SlackKeyStore>>,
    /// One change of the keys at a time, from Slack's answer to the file.
    changing: tokio::sync::Mutex<()>,
    /// One list of channels at a time: those who wait use the same.
    listing: tokio::sync::Mutex<()>,
    generation: watch::Sender<u64>,
}

/// The connection to Slack, shared by the core and the daemon's Slack loop.
#[derive(Clone)]
pub struct SlackConnection {
    api: SlackApi,
    shared: Arc<Shared>,
}

impl SlackConnection {
    pub(crate) fn new(api: SlackApi) -> Self {
        Self {
            api,
            shared: Arc::new(Shared {
                live: Mutex::new(Live {
                    session: None,
                    unreadable: false,
                    line: SlackLine::Connecting,
                    people: HashMap::new(),
                    closed_channels: HashSet::new(),
                    channels: None,
                }),
                store: Mutex::new(None),
                changing: tokio::sync::Mutex::new(()),
                listing: tokio::sync::Mutex::new(()),
                generation: watch::Sender::new(0),
            }),
        }
    }

    fn live(&self) -> MutexGuard<'_, Live> {
        self.shared
            .live
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn store(&self) -> Option<SlackKeyStore> {
        self.shared
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn api(&self) -> &SlackApi {
        &self.api
    }

    pub fn session(&self) -> Option<SlackSession> {
        self.live().session.clone()
    }

    /// Changes whenever the workspace is connected, connected again, or
    /// disconnected.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.shared.generation.subscribe()
    }

    /// Whether `session` is still the connected one.
    fn is_current(live: &Live, session: &SlackSession) -> bool {
        live.session
            .as_ref()
            .is_some_and(|current| current.generation == session.generation)
    }

    /// Puts other keys, or none, in place and forgets what the earlier ones
    /// learned.
    fn replace(&self, stored: Option<SlackStored>, unreadable: bool) {
        self.shared.generation.send_modify(|generation| {
            *generation += 1;
            *self.live() = Live {
                session: stored.map(|stored| SlackSession {
                    keys: stored.keys,
                    workspace: stored.workspace,
                    generation: *generation,
                }),
                unreadable,
                line: SlackLine::Connecting,
                people: HashMap::new(),
                closed_channels: HashSet::new(),
                channels: None,
            };
        });
    }

    /// Records how the line is; whether that is news.
    pub fn set_line(&self, session: &SlackSession, line: SlackLine) -> bool {
        let mut live = self.live();
        if !Self::is_current(&live, session) || live.line == line {
            return false;
        }
        live.line = line;
        true
    }

    /// What Slack says of a person, at most ten minutes old. Somebody Slack
    /// does not know is no member.
    pub async fn person(
        &self,
        session: &SlackSession,
        id: &str,
    ) -> Result<SlackPerson, SlackFailure> {
        if let Some((read_at, person)) = self.live().people.get(id)
            && read_at.elapsed() < PERSON_KEPT
        {
            return Ok(person.clone());
        }
        self.ask_for_person(session, id).await
    }

    async fn ask_for_person(
        &self,
        session: &SlackSession,
        id: &str,
    ) -> Result<SlackPerson, SlackFailure> {
        let person = match self
            .api
            .person(&session.keys, &session.workspace.id, id)
            .await
        {
            Ok(person) => person,
            Err(SlackFailure::NotFound) => SlackPerson {
                id: id.to_owned(),
                name: "Somebody".into(),
                full_member: false,
            },
            Err(failure) => return Err(failure),
        };
        let mut live = self.live();
        if Self::is_current(&live, session) {
            if live.people.len() >= PEOPLE_KEPT_MAX {
                live.people
                    .retain(|_, (read_at, _)| read_at.elapsed() < PERSON_KEPT);
            }
            if live.people.len() < PEOPLE_KEPT_MAX {
                live.people
                    .insert(id.to_owned(), (Instant::now(), person.clone()));
            }
        }
        Ok(person)
    }

    /// The channels an admin can choose from, at most half a minute old.
    async fn channels(&self, session: &SlackSession) -> Result<KnownChannels, SlackFailure> {
        let _one = self.shared.listing.lock().await;
        if let Some((read_at, channels)) = &self.live().channels
            && read_at.elapsed() < CHANNELS_KEPT
        {
            return Ok(channels.clone());
        }
        let channels: KnownChannels = self.api.channels(&session.keys).await?.into();
        let mut live = self.live();
        if Self::is_current(&live, session) {
            live.channels = Some((Instant::now(), channels.clone()));
        }
        Ok(channels)
    }

    /// Records whether the bot is in a linked channel; whether that is news.
    pub fn set_in_channel(&self, session: &SlackSession, channel: &str, inside: bool) -> bool {
        let mut live = self.live();
        if !Self::is_current(&live, session) {
            return false;
        }
        if inside {
            live.closed_channels.remove(channel)
        } else {
            live.closed_channels.insert(channel.to_owned())
        }
    }
}

impl Default for SlackConnection {
    fn default() -> Self {
        Self::new(SlackApi::default())
    }
}

impl CoreRuntime {
    /// Uses the Slack keys stored under `state_directory`, if any. `Err` when
    /// they are stored but unreadable: Slack then stays off until it is
    /// connected again or disconnected.
    pub fn configure_slack(
        &mut self,
        state_directory: &Path,
        api: SlackApi,
    ) -> Result<(), SlackStoreError> {
        let store = SlackKeyStore {
            directory: state_directory.join(SLACK_DIRECTORY),
        };
        let connection = SlackConnection::new(api);
        let loaded = store.load();
        *connection
            .shared
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(store);
        connection.replace(loaded.as_ref().ok().cloned().flatten(), loaded.is_err());
        self.slack = connection;
        loaded.map(|_| ())
    }

    pub fn slack_connection(&self) -> SlackConnection {
        self.slack.clone()
    }

    /// The links that count for `session`: none of another workspace.
    pub fn slack_links_of(&self, session: &SlackSession) -> &[SlackLink] {
        self.store.slack_links().of_workspace(&session.workspace.id)
    }

    /// The links people see: those of the connected workspace, or all that are
    /// kept while none is.
    pub(crate) fn current_slack_links(&self) -> &[SlackLink] {
        match &self.slack.live().session {
            Some(session) => self.slack_links_of(session),
            None => &self.store.slack_links().links,
        }
    }

    /// Exactly what a client may know of the connection.
    pub fn slack_status(&self) -> Value {
        // Looks at the connection itself, so before that is held.
        let links = self.current_slack_links();
        let live = self.slack.live();
        let mut status = json!({ "createAppUrl": create_app_url() });
        match &live.session {
            Some(session) => {
                status["workspaceName"] = session.workspace.name.as_str().into();
                status["botName"] = session.workspace.bot_name.as_str().into();
                status["connectedAtEpochMs"] = session.workspace.connected_at_epoch_ms.into();
                status["state"] = match &live.line {
                    SlackLine::Connecting => "connecting",
                    SlackLine::Connected => "connected",
                    SlackLine::Down(_) => "disconnected",
                }
                .into();
            }
            None => {
                status["state"] = if live.unreadable {
                    "disconnected"
                } else {
                    "notConnected"
                }
                .into();
            }
        }
        if live.unreadable {
            status["reason"] = "storedUnreadable".into();
        } else if let (Some(_), SlackLine::Down(why)) = (&live.session, &live.line) {
            status["reason"] = match why {
                SlackDown::TokenRejected => "tokenRejected",
                SlackDown::ScopesMissing(_) => "scopeMissing",
                SlackDown::Unreachable => "unreachable",
                SlackDown::RateLimited => "rateLimited",
            }
            .into();
            if let SlackDown::ScopesMissing(scopes) = why {
                status["missingScopes"] = json!(scopes);
            }
        }
        status["links"] = links
            .iter()
            .map(|link| {
                json!({
                    "projectId": link.project_id,
                    "channelId": link.channel_id,
                    "channelName": link.channel_name,
                    "isPrivate": link.private,
                    "approvers": link
                        .approvers
                        .iter()
                        .map(|person| json!({ "id": person.id, "name": person.name }))
                        .collect::<Vec<_>>(),
                    "botInChannel": !live.closed_channels.contains(&link.channel_id),
                })
            })
            .collect();
        status
    }
}
