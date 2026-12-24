//! Requests: a person asks for something in a chat thread, the Product Owner
//! finds out what they mean and defines it, and a person approves that.
//!
//! This is the seam to a chat. A channel reports messages and decisions here
//! and fetches what its thread is still to be told (`post.rs`); nothing here
//! knows how a chat works. The agent's side is in `turn.rs` and `answer.rs`.
//! Approving one starts work only when it was made in a Project whose
//! requests are built (`build.rs`).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use termloop_domain::{
    AgentLaunchSelection, REQUEST_TEXT_MAX_BYTES, RequestAuthor, RequestDefinitionState,
    RequestMessage, RequestPerson, RequestPersonKind, RequestPostKind, RequestRecord, RequestState,
    RequestThread, TEAM_AGENT_PRODUCT_OWNER_ID, TeamAgent, valid_request_text,
};

use crate::runtime::playbook_fixer::submission::one_line;
use crate::session_launch::PRODUCT_OWNER_PROVIDER;
use crate::{CoreError, CoreRuntime, required_string, store_error};

mod answer;
mod build;
mod post;
mod runs;
mod turn;

pub use post::{DueRequestPost, RequestPostContent, RequestPostRetry};
pub use turn::{PreparedRequestCheckout, RequestPreparation};
pub(crate) use turn::{REQUEST_WORKSPACES, RequestRuntime};

#[cfg(test)]
mod tests;

const LIST_DEFAULT: usize = 50;
const LIST_MAX: usize = 200;

/// A person's message in a linked channel. The caller has checked that the
/// person may ask for something there.
#[derive(Debug, Clone)]
pub struct IncomingRequestMessage {
    pub project_id: String,
    pub channel_id: String,
    pub channel_name: String,
    pub thread_key: String,
    pub message_key: String,
    pub permalink: Option<String>,
    pub person: RequestPerson,
    pub text: String,
    /// It addresses the bot, so it opens a request where there is none.
    pub starts: bool,
    /// What people wrote in the thread before it, oldest first. Looked at
    /// only when the message opens a request.
    pub earlier: Vec<EarlierRequestMessage>,
}

#[derive(Debug, Clone)]
pub struct EarlierRequestMessage {
    pub message_key: String,
    pub person: RequestPerson,
    pub text: String,
    pub sent_at_epoch_ms: u64,
}

/// What became of a message. Only `Recorded` changed anything, durably.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestIntake {
    Recorded {
        request_id: String,
    },
    Duplicate,
    /// Approved, cancelled, or as long as a request may get.
    Closed,
    TooManyOpen,
    NoSuchRequest,
    AgentUnavailable,
}

/// A thread whose replies still matter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequestThread {
    pub request_id: String,
    pub project_id: String,
    pub channel_id: String,
    pub thread_key: String,
    pub newest_message_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestDecision {
    Approve,
    Change { text: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestRefusal {
    NotOpen,
    DefinitionReplaced,
    Busy,
    AgentUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestChange {
    Made,
    Refused(RequestRefusal),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListParams {
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DecideParams {
    request_id: String,
    definition_id: String,
    decision: DecisionKind,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum DecisionKind {
    Approve,
    Change,
}

/// Without control characters or space around it.
fn plain_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Plain text, cut to what a message holds.
fn message_text(text: &str) -> String {
    let text = plain_text(text);
    let mut end = text.len().min(REQUEST_TEXT_MAX_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].trim_end().to_owned()
}

fn named(person: RequestPerson) -> RequestPerson {
    let name = one_line(&person.name, 256);
    RequestPerson {
        name: if name.is_empty() {
            person.id.clone()
        } else {
            name
        },
        ..person
    }
}

fn message_of(person: RequestPerson, text: String, now: u64) -> RequestMessage {
    RequestMessage {
        id: termloop_platform::generate_opaque_id(),
        author: RequestAuthor::Person { person },
        text,
        before_the_request: false,
        questions: Vec::new(),
        definition_id: None,
        sent_at_epoch_ms: now,
        delivery: None,
        started_over: false,
        message_key: None,
    }
}

impl CoreRuntime {
    /// Takes a person's message into the request of its thread, or opens one.
    /// The same message changes nothing a second time.
    pub fn receive_request_message(
        &mut self,
        incoming: IncomingRequestMessage,
        now: u64,
    ) -> Result<RequestIntake, CoreError> {
        if !self.project_exists(&incoming.project_id) {
            return Ok(RequestIntake::NoSuchRequest);
        }
        let in_channel = |request: &&RequestRecord| {
            request.project_id == incoming.project_id
                && request.thread.channel_id == incoming.channel_id
        };
        let requests = self.store.requests();
        if requests
            .iter()
            .filter(in_channel)
            .any(|request| request.knows_message(&incoming.message_key))
        {
            return Ok(RequestIntake::Duplicate);
        }
        let known = requests
            .iter()
            .filter(in_channel)
            .find(|request| request.thread.thread_key == incoming.thread_key)
            .cloned();
        let message = RequestMessage {
            message_key: Some(incoming.message_key.clone()),
            ..message_of(
                named(incoming.person.clone()),
                message_text(&incoming.text),
                now,
            )
        };
        let request = match known {
            Some(mut request) => {
                if request.state.is_closed() || !request.has_room_for(&message.text) {
                    return Ok(RequestIntake::Closed);
                }
                let request_id = request.id.clone();
                let failed = request.state == RequestState::Failed;
                // Nothing to answer, unless it asks to try again.
                if message.text.is_empty() && !failed {
                    return Ok(RequestIntake::Recorded { request_id });
                }
                if failed && !self.store.has_room_for_open_request(&request.project_id) {
                    return Ok(RequestIntake::TooManyOpen);
                }
                request.hear(message, termloop_platform::generate_opaque_id());
                request
            }
            None if !incoming.starts => return Ok(RequestIntake::NoSuchRequest),
            None if self.product_owner().is_none() => {
                return Ok(RequestIntake::AgentUnavailable);
            }
            None if !self.store.has_room_for_open_request(&incoming.project_id) => {
                return Ok(RequestIntake::TooManyOpen);
            }
            None => {
                let build = self.build_of_new_request(&incoming.project_id);
                RequestRecord {
                    build,
                    ..new_request(incoming, message)
                }
            }
        };
        let request_id = request.id.clone();
        self.keep_request(request)?;
        Ok(RequestIntake::Recorded { request_id })
    }

    /// For catching up after a channel was away: every thread whose replies
    /// still count, and the last one that came in. Newest activity first.
    pub fn open_request_threads(&self) -> Vec<OpenRequestThread> {
        let mut requests = self
            .store
            .requests()
            .iter()
            .filter(|request| !request.state.is_closed())
            .collect::<Vec<_>>();
        requests.sort_by_key(|request| std::cmp::Reverse(request.updated_at_epoch_ms));
        requests
            .into_iter()
            .map(|request| OpenRequestThread {
                request_id: request.id.clone(),
                project_id: request.project_id.clone(),
                channel_id: request.thread.channel_id.clone(),
                thread_key: request.thread.thread_key.clone(),
                newest_message_key: request.newest_message_key.clone(),
            })
            .collect()
    }

    /// Approves exactly the definition that was shown, or asks for a change
    /// of it. The caller has checked that `by` may decide.
    pub fn decide_request(
        &mut self,
        request_id: &str,
        definition_id: &str,
        decision: RequestDecision,
        by: RequestPerson,
        now: u64,
    ) -> Result<RequestChange, CoreError> {
        let mut request = self.known_request(request_id)?;
        let refused = |refusal| Ok(RequestChange::Refused(refusal));
        let Some(definition) = &request.definition else {
            return refused(RequestRefusal::NotOpen);
        };
        if definition.id != definition_id || definition.state == RequestDefinitionState::Replaced {
            return refused(RequestRefusal::DefinitionReplaced);
        }
        // Asking for a change only adds to what a running turn is answered
        // with next, so it is never too early.
        match request.state {
            RequestState::WaitingForApproval => {}
            RequestState::WaitingForAgent | RequestState::Working => {
                if decision == RequestDecision::Approve {
                    return refused(RequestRefusal::Busy);
                }
            }
            _ => return refused(RequestRefusal::NotOpen),
        }
        let by = named(by);
        match decision {
            RequestDecision::Approve => {
                request.approve(by, termloop_platform::generate_opaque_id(), now);
            }
            RequestDecision::Change { text } => {
                let text = message_text(&text);
                if !valid_request_text(&text, REQUEST_TEXT_MAX_BYTES) {
                    return Err(CoreError::InvalidParams("text".into()));
                }
                if self.product_owner().is_none() {
                    return refused(RequestRefusal::AgentUnavailable);
                }
                if !request.has_room_for(&text) {
                    return refused(RequestRefusal::Busy);
                }
                // The thread has not seen what was written elsewhere.
                let is_new_to_the_thread = by.kind == RequestPersonKind::Admin;
                let message = message_of(by, text, now);
                let message_id = message.id.clone();
                request.replace_definition();
                request.hear(message, termloop_platform::generate_opaque_id());
                if is_new_to_the_thread {
                    request.post(
                        termloop_platform::generate_opaque_id(),
                        RequestPostKind::Reply { message_id },
                    );
                }
            }
        }
        self.keep_request(request.clone())?;
        // Kept already, so a start that fails now is made up for later.
        self.advance_request_build(request, now);
        Ok(RequestChange::Made)
    }

    /// `request.decide`, `request.cancel` and `request.retry`, by an admin.
    pub fn change_request(
        &mut self,
        method: &str,
        params: Value,
        by: RequestPerson,
        now: u64,
    ) -> Result<(Value, RequestChange), CoreError> {
        let (request_id, change) = if method == "request.decide" {
            let params: DecideParams = serde_json::from_value(params)
                .map_err(|_| CoreError::InvalidParams("decision".into()))?;
            let decision = match (params.decision, params.text) {
                (DecisionKind::Approve, _) => RequestDecision::Approve,
                (DecisionKind::Change, Some(text)) => RequestDecision::Change { text },
                (DecisionKind::Change, None) => {
                    return Err(CoreError::InvalidParams("text".into()));
                }
            };
            let change =
                self.decide_request(&params.request_id, &params.definition_id, decision, by, now)?;
            (params.request_id, change)
        } else {
            let request_id = required_string(&params, "requestId")?;
            let change = match method {
                "request.cancel" => self.cancel_request(&request_id, by, now)?,
                "request.retry" => self.retry_request(&request_id, now)?,
                _ => return Err(CoreError::MethodNotFound),
            };
            (request_id, change)
        };
        let mut answer = self.request_value(&request_id)?;
        if let RequestChange::Refused(refusal) = change {
            answer["refusal"] = json!(refusal);
        }
        Ok((answer, change))
    }

    /// Ends it for good, whatever its agent is doing.
    fn cancel_request(
        &mut self,
        request_id: &str,
        by: RequestPerson,
        now: u64,
    ) -> Result<RequestChange, CoreError> {
        let mut request = self.known_request(request_id)?;
        if request.state.is_closed() {
            return Ok(RequestChange::Refused(RequestRefusal::NotOpen));
        }
        let mut turn = self.current_request_turn(&request);
        if let Some(turn) = &mut turn {
            turn.cancelled(now);
        }
        request.cancel(named(by), termloop_platform::generate_opaque_id(), now);
        self.keep_request_after_turn(request, turn)?;
        self.stop_request_run(request_id);
        Ok(RequestChange::Made)
    }

    fn retry_request(&mut self, request_id: &str, now: u64) -> Result<RequestChange, CoreError> {
        let mut request = self.known_request(request_id)?;
        if request.state == RequestState::Approved {
            let busy = request.open_build().is_some();
            return Ok(if self.retry_request_build(request, now)? {
                RequestChange::Made
            } else if busy {
                RequestChange::Refused(RequestRefusal::Busy)
            } else {
                RequestChange::Refused(RequestRefusal::NotOpen)
            });
        }
        let refusal = if request.state.is_the_agents() {
            RequestRefusal::Busy
        } else if request.state != RequestState::Failed {
            RequestRefusal::NotOpen
        } else if self.product_owner().is_none() {
            RequestRefusal::AgentUnavailable
        } else if !self.store.has_room_for_open_request(&request.project_id) {
            RequestRefusal::Busy
        } else {
            request.ask(termloop_platform::generate_opaque_id(), now);
            self.keep_request(request)?;
            return Ok(RequestChange::Made);
        };
        Ok(RequestChange::Refused(refusal))
    }

    pub(crate) fn list_requests(&self, params: Value) -> Result<Value, CoreError> {
        let params: ListParams = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("request.list".into()))?;
        let limit = params.limit.unwrap_or(LIST_DEFAULT);
        if !(1..=LIST_MAX).contains(&limit) {
            return Err(CoreError::InvalidParams("limit".into()));
        }
        let mut requests = self
            .store
            .requests()
            .iter()
            .filter(|request| {
                params
                    .project_id
                    .as_ref()
                    .is_none_or(|id| *id == request.project_id)
            })
            .collect::<Vec<_>>();
        requests.sort_by_key(|request| std::cmp::Reverse(request.updated_at_epoch_ms));
        requests.truncate(limit);
        Ok(json!({
            "requests": requests
                .into_iter()
                .map(|request| self.summary_value(request))
                .collect::<Vec<_>>(),
        }))
    }

    pub(crate) fn get_request(&self, params: Value) -> Result<Value, CoreError> {
        self.request_value(&required_string(&params, "requestId")?)
    }

    fn summary_value(&self, request: &RequestRecord) -> Value {
        let mut source = json!({
            "kind": "slack",
            "channelId": request.thread.channel_id,
            "channelName": request.thread.channel_name,
        });
        if let Some(permalink) = &request.thread.permalink {
            source["permalink"] = json!(permalink);
        }
        let mut summary = json!({
            "id": request.id,
            "projectId": request.project_id,
            "title": request.title,
            "state": request.state,
            "requestedBy": request.requested_by,
            "teamAgentId": TEAM_AGENT_PRODUCT_OWNER_ID,
            "teamAgentName": self
                .team_agent(Some(TEAM_AGENT_PRODUCT_OWNER_ID))
                .map(|agent| agent.name),
            "createdAtEpochMs": request.created_at_epoch_ms,
            "updatedAtEpochMs": request.updated_at_epoch_ms,
            "source": source,
        });
        if let Some(build) = self.request_build_value(request) {
            summary["build"] = build;
        }
        summary
    }

    /// Everything of it that people may see: not where its agent's own
    /// conversation is, nor the keys of its messages.
    fn request_value(&self, id: &str) -> Result<Value, CoreError> {
        let request = self.known_request(id)?;
        let mut value = self.summary_value(&request);
        value["messages"] = request
            .messages
            .iter()
            .map(|message| {
                let mut row = json!(message);
                if let Some(fields) = row.as_object_mut() {
                    fields.remove("messageKey");
                    fields.remove("beforeTheRequest");
                }
                row
            })
            .collect();
        if let Some(definition) = &request.definition {
            value["definition"] = json!(definition);
        }
        if let Some(failure) = request.failure {
            value["failure"] = json!(failure);
        }
        if let Some(detail) = &request.detail {
            value["detail"] = json!(detail);
        }
        Ok(json!({ "request": value }))
    }

    /// The Product Owner as an admin left it, when it can run here. Another
    /// provider's agent reads files only through a shell of its own, which
    /// this one must not have.
    fn product_owner(&self) -> Option<(TeamAgent, AgentLaunchSelection)> {
        self.launchable_team_agent(TEAM_AGENT_PRODUCT_OWNER_ID)
            .ok()
            .filter(|(agent, _)| agent.provider == PRODUCT_OWNER_PROVIDER)
    }

    fn known_request(&self, id: &str) -> Result<RequestRecord, CoreError> {
        self.store
            .request(id)
            .filter(|request| self.project_exists(&request.project_id))
            .cloned()
            .ok_or(CoreError::NotFound)
    }

    fn keep_request(&mut self, request: RequestRecord) -> Result<(), CoreError> {
        self.store
            .keep_request(&self.write_authority, request)
            .map_err(store_error)
    }
}

fn new_request(incoming: IncomingRequestMessage, message: RequestMessage) -> RequestRecord {
    let earlier = incoming
        .earlier
        .into_iter()
        .map(|earlier| RequestMessage {
            before_the_request: true,
            message_key: Some(earlier.message_key),
            ..message_of(
                named(earlier.person),
                message_text(&earlier.text),
                earlier.sent_at_epoch_ms,
            )
        })
        .collect();
    RequestRecord::new(
        termloop_platform::generate_opaque_id(),
        incoming.project_id,
        RequestThread {
            channel_id: incoming.channel_id,
            channel_name: incoming.channel_name,
            thread_key: incoming.thread_key,
            permalink: incoming.permalink,
        },
        named(incoming.person),
        message,
        earlier,
        termloop_platform::generate_opaque_id(),
    )
}
