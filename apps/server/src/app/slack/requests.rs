//! What Slack needs from the requests, whoever keeps them.

use std::future::Future;

use termloop_core::slack::PostContent;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SlackAuthor {
    pub(super) id: String,
    pub(super) name: String,
}

/// What somebody wrote in a linked channel. `message_key` and `thread_key`
/// are Slack's `ts`.
#[derive(Clone)]
#[allow(dead_code)] // Until the requests are joined.
pub(super) struct IncomingRequestMessage {
    pub(super) project_id: String,
    pub(super) channel_id: String,
    pub(super) channel_name: String,
    pub(super) thread_key: String,
    pub(super) message_key: String,
    pub(super) permalink: Option<String>,
    pub(super) person: SlackAuthor,
    pub(super) text: String,
    /// It mentions the bot, so it may start a request.
    pub(super) starts: bool,
    /// What people wrote in the thread before a request started in it, oldest
    /// first.
    pub(super) earlier: Vec<EarlierRequestMessage>,
}

#[derive(Clone, PartialEq, Eq)]
#[allow(dead_code)] // Until the requests are joined.
pub(super) struct EarlierRequestMessage {
    pub(super) message_key: String,
    pub(super) person: SlackAuthor,
    pub(super) text: String,
    pub(super) sent_at_epoch_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // Until the requests are joined.
pub(super) enum RequestIntake {
    Recorded { request_id: String },
    Duplicate,
    Closed,
    TooManyOpen,
    NoSuchRequest,
    AgentUnavailable,
}

#[derive(Debug, Clone)]
pub(super) struct OpenRequestThread {
    pub(super) request_id: String,
    pub(super) project_id: String,
    pub(super) channel_id: String,
    pub(super) thread_key: String,
    pub(super) newest_message_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Until the requests are joined.
pub(super) enum ApprovalOutcome {
    Approved,
    NotOpen,
    DefinitionReplaced,
    Busy,
    AgentUnavailable,
}

#[derive(Clone)]
pub(super) struct RequestPost {
    pub(super) id: String,
    pub(super) channel_id: String,
    pub(super) thread_key: String,
    pub(super) content: PostContent,
    pub(super) created_at_epoch_ms: u64,
}

/// It could not be made durable, so Slack must not be told that it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Until the requests are joined.
pub(super) struct NotRecorded;

pub(super) trait Requests: Send + Sync + 'static {
    /// Idempotent by channel and `message_key`; durable once it answers.
    fn receive(
        &self,
        message: IncomingRequestMessage,
    ) -> impl Future<Output = Result<RequestIntake, NotRecorded>> + Send;

    fn open_threads(&self) -> impl Future<Output = Vec<OpenRequestThread>> + Send;

    /// The caller has checked that `person` may approve.
    fn approve(
        &self,
        request_id: &str,
        definition_id: &str,
        person: SlackAuthor,
    ) -> impl Future<Output = Result<ApprovalOutcome, NotRecorded>> + Send;

    /// In order within each thread.
    fn due_posts(&self, now: u64) -> impl Future<Output = Vec<RequestPost>> + Send;

    fn delivered(&self, post_id: &str, message_key: &str) -> impl Future<Output = ()> + Send;

    /// `retry_at` is `None` when it will never arrive.
    fn failed(&self, post_id: &str, retry_at: Option<u64>) -> impl Future<Output = ()> + Send;
}

/// A server that keeps no requests: nothing starts and nothing is posted.
pub(super) struct NoRequests;

impl Requests for NoRequests {
    async fn receive(&self, _: IncomingRequestMessage) -> Result<RequestIntake, NotRecorded> {
        Ok(RequestIntake::AgentUnavailable)
    }

    async fn open_threads(&self) -> Vec<OpenRequestThread> {
        Vec::new()
    }

    async fn approve(
        &self,
        _: &str,
        _: &str,
        _: SlackAuthor,
    ) -> Result<ApprovalOutcome, NotRecorded> {
        Ok(ApprovalOutcome::NotOpen)
    }

    async fn due_posts(&self, _: u64) -> Vec<RequestPost> {
        Vec::new()
    }

    async fn delivered(&self, _: &str, _: &str) {}

    async fn failed(&self, _: &str, _: Option<u64>) {}
}
