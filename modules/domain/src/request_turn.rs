//! One turn of a request's agent, as the list of agent runs knows it. It says
//! how the turn went, and of what people and the agent wrote only the title.

use serde::{Deserialize, Serialize};

use crate::{REQUEST_TITLE_MAX_CHARS, RequestFailure, RequestMessage, RequestRecord};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestTurnEnd {
    /// It has a question for the people.
    Asked,
    /// It answered without one.
    Replied,
    /// It wrote a definition.
    Defined,
    Failed,
    Cancelled,
}

/// What became of the conversation the turns before it had.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestTurnConversation {
    Continued,
    /// It could not go on, so a new one read the whole thread.
    StartedOver,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestTurnRecord {
    pub id: String,
    pub request_id: String,
    pub project_id: String,
    /// The request's title as it was.
    pub title: String,
    pub channel_name: String,
    /// As it was named then. Provider and model are noted like any run's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    pub asked_at_epoch_ms: u64,
    /// Absent while it waits, and when nobody knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_epoch_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_epoch_ms: Option<u64>,
    /// Present exactly for a finished one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<RequestTurnEnd>,
    /// Present exactly for a failed one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<RequestFailure>,
    /// Absent for the first turn, and when nobody knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<RequestTurnConversation>,
    /// The message it ended with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

impl RequestTurnEnd {
    fn of(message: &RequestMessage) -> Self {
        if message.definition_id.is_some() {
            Self::Defined
        } else if message.questions.is_empty() {
            Self::Replied
        } else {
            Self::Asked
        }
    }
}

impl RequestTurnRecord {
    /// The turn a request waits for or that works on it.
    pub fn current(request: &RequestRecord) -> Option<Self> {
        let turn = request.turn.as_ref()?;
        Some(Self::of(request, turn.id.clone(), turn.asked_at_epoch_ms))
    }

    /// The turn a message of the agent came from, when nothing else is known
    /// of it.
    pub fn of_message(request: &RequestRecord, message: &RequestMessage) -> Self {
        let mut turn = Self::of(request, message.id.clone(), message.sent_at_epoch_ms);
        turn.answered(message);
        turn
    }

    fn of(request: &RequestRecord, id: String, asked_at_epoch_ms: u64) -> Self {
        Self {
            id,
            request_id: request.id.clone(),
            project_id: request.project_id.clone(),
            title: request.title.clone(),
            channel_name: request.thread.channel_name.clone(),
            agent_name: None,
            asked_at_epoch_ms,
            started_at_epoch_ms: None,
            finished_at_epoch_ms: None,
            end: None,
            failure: None,
            conversation: None,
            message_id: None,
        }
    }

    /// Ends it with the agent's own message.
    pub fn answered(&mut self, message: &RequestMessage) {
        if let crate::RequestAuthor::Agent { name } = &message.author {
            self.agent_name = Some(name.clone());
        }
        if message.started_over {
            self.conversation = Some(RequestTurnConversation::StartedOver);
        }
        self.message_id = Some(message.id.clone());
        self.end(RequestTurnEnd::of(message), message.sent_at_epoch_ms);
    }

    pub fn failed(&mut self, failure: RequestFailure, now: u64) {
        self.failure = Some(failure);
        self.end(RequestTurnEnd::Failed, now);
    }

    pub fn cancelled(&mut self, now: u64) {
        self.end(RequestTurnEnd::Cancelled, now);
    }

    fn end(&mut self, end: RequestTurnEnd, now: u64) {
        self.end = Some(end);
        self.finished_at_epoch_ms = Some(now);
    }

    pub fn is_valid(&self) -> bool {
        let line = |text: &str, max: usize| {
            !text.trim().is_empty() && text.len() <= max && !text.chars().any(char::is_control)
        };
        [&self.id, &self.request_id, &self.project_id]
            .into_iter()
            .chain(&self.message_id)
            .all(|id| line(id, 256))
            && line(&self.title, REQUEST_TITLE_MAX_CHARS * 4)
            && line(&self.channel_name, 256)
            && self
                .agent_name
                .as_deref()
                .is_none_or(|name| line(name, 400))
            && self.end.is_some() == self.finished_at_epoch_ms.is_some()
            && (self.end == Some(RequestTurnEnd::Failed)) == self.failure.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RequestAuthor, RequestPerson, RequestPersonKind, RequestThread};

    fn message(author: RequestAuthor) -> RequestMessage {
        RequestMessage {
            id: "message".into(),
            author,
            text: "Can Dana export payments?".into(),
            before_the_request: false,
            questions: vec![],
            definition_id: None,
            sent_at_epoch_ms: 10,
            delivery: None,
            started_over: false,
            message_key: Some("key".into()),
        }
    }

    #[test]
    fn a_turn_ends_with_what_its_message_is() {
        let dana = RequestPerson {
            kind: RequestPersonKind::Slack,
            id: "U1".into(),
            name: "Dana".into(),
        };
        let asked = message(RequestAuthor::Person {
            person: dana.clone(),
        });
        let thread = RequestThread {
            channel_id: "C1".into(),
            channel_name: "ideas".into(),
            thread_key: "1".into(),
            permalink: None,
        };
        let request = RequestRecord::new(
            "request".into(),
            "project".into(),
            thread,
            dana,
            asked,
            vec![],
            "turn".into(),
        );
        let current = RequestTurnRecord::current(&request).unwrap();
        assert!(current.is_valid() && current.end.is_none());
        assert_eq!(
            (current.id.as_str(), current.asked_at_epoch_ms),
            ("turn", 10)
        );

        let mut answer = message(RequestAuthor::Agent {
            name: "Product Owner".into(),
        });
        let end = |answer: &RequestMessage| {
            let turn = RequestTurnRecord::of_message(&request, answer);
            assert!(turn.is_valid() && turn.started_at_epoch_ms.is_none());
            assert!(!format!("{turn:?}").contains("One thing"));
            turn.end.unwrap()
        };
        answer.text = "One thing.".into();
        assert_eq!(end(&answer), RequestTurnEnd::Replied);
        answer.questions = vec!["Which month?".into()];
        assert_eq!(end(&answer), RequestTurnEnd::Asked);
        answer.questions.clear();
        answer.definition_id = Some("definition".into());
        assert_eq!(end(&answer), RequestTurnEnd::Defined);

        let mut failed = current;
        failed.failed(RequestFailure::NoAnswer, 20);
        assert!(failed.is_valid());
        failed.failure = None;
        assert!(!failed.is_valid());
    }
}
