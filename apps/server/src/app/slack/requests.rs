//! What Slack needs from the requests, and how Core gives it.

use std::future::Future;

use termloop_core::slack::{DefinitionContent, PostContent};
use termloop_core::{
    CoreError, DueRequestPost, IncomingRequestMessage, OpenRequestThread, RequestAuthor,
    RequestChange, RequestDecision, RequestFailure, RequestIntake, RequestPerson,
    RequestPostContent, RequestPostRetry,
};

use super::super::{AppState, request};

/// The next thing to say in a thread.
#[derive(Clone)]
pub(super) struct ThreadPost {
    pub(super) id: String,
    pub(super) channel_id: String,
    pub(super) thread_key: String,
    pub(super) content: PostContent,
    /// The definition nobody replaced or decided on yet; the buttons of any
    /// other are taken away.
    pub(super) open_definition_id: Option<String>,
    pub(super) waiting_since_epoch_ms: u64,
}

/// It could not be made durable, so Slack must not be told that it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NotRecorded;

impl From<CoreError> for NotRecorded {
    fn from(error: CoreError) -> Self {
        tracing::warn!(%error, "a request could not be changed from Slack");
        Self
    }
}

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
        person: RequestPerson,
    ) -> impl Future<Output = Result<RequestChange, NotRecorded>> + Send;

    /// At most one of each thread, the same until it is reported.
    fn due_posts(&self, now: u64) -> impl Future<Output = Vec<ThreadPost>> + Send;

    fn delivered(
        &self,
        post_id: &str,
        message_key: &str,
    ) -> impl Future<Output = Result<(), NotRecorded>> + Send;

    fn failed(
        &self,
        post_id: &str,
        retry: RequestPostRetry,
    ) -> impl Future<Output = Result<(), NotRecorded>> + Send;
}

pub(super) struct CoreRequests(pub(super) AppState);

impl Requests for CoreRequests {
    async fn receive(&self, message: IncomingRequestMessage) -> Result<RequestIntake, NotRecorded> {
        let now = termloop_platform::current_epoch_ms();
        let intake = self
            .0
            .core
            .lock()
            .await
            .receive_request_message(message, now)?;
        if matches!(intake, RequestIntake::Recorded { .. }) {
            request::announce(&self.0).await;
        }
        Ok(intake)
    }

    async fn open_threads(&self) -> Vec<OpenRequestThread> {
        self.0.core.lock().await.open_request_threads()
    }

    async fn approve(
        &self,
        request_id: &str,
        definition_id: &str,
        person: RequestPerson,
    ) -> Result<RequestChange, NotRecorded> {
        let now = termloop_platform::current_epoch_ms();
        let change = self.0.core.lock().await.decide_request(
            request_id,
            definition_id,
            RequestDecision::Approve,
            person,
            now,
        )?;
        if change == RequestChange::Made {
            request::announce(&self.0).await;
        }
        Ok(change)
    }

    async fn due_posts(&self, now: u64) -> Vec<ThreadPost> {
        let due = self.0.core.lock().await.due_request_posts(now);
        due.into_iter().map(thread_post).collect()
    }

    async fn delivered(&self, post_id: &str, message_key: &str) -> Result<(), NotRecorded> {
        self.0
            .core
            .lock()
            .await
            .request_post_delivered(post_id, message_key)?;
        request::invalidate(&self.0).await;
        Ok(())
    }

    async fn failed(&self, post_id: &str, retry: RequestPostRetry) -> Result<(), NotRecorded> {
        self.0
            .core
            .lock()
            .await
            .request_post_failed(post_id, retry)?;
        if retry == RequestPostRetry::Never {
            request::invalidate(&self.0).await;
        }
        Ok(())
    }
}

fn thread_post(post: DueRequestPost) -> ThreadPost {
    ThreadPost {
        content: match post.content {
            RequestPostContent::Reply {
                author: RequestAuthor::Person { person },
                text,
                ..
            } => PostContent::ChangeAsked {
                by: person.name,
                text,
            },
            RequestPostContent::Reply {
                author: RequestAuthor::Agent { .. },
                text,
                questions,
                started_over,
                definition_stands,
            } => PostContent::Reply {
                text,
                questions,
                started_over,
                definition_stands,
            },
            RequestPostContent::Definition { definition, builds } => {
                PostContent::Definition(DefinitionContent {
                    request_id: post.request_id,
                    definition_id: definition.id,
                    title: definition.title,
                    goal: definition.goal,
                    acceptance_criteria: definition.acceptance_criteria,
                    out_of_scope: definition.out_of_scope,
                    notes: definition.notes,
                    builds,
                })
            }
            RequestPostContent::Build { news } => super::builds::post(news),
            RequestPostContent::Approved { by, .. } => PostContent::Approved { by: by.name },
            RequestPostContent::Cancelled { by } => PostContent::Cancelled { by: by.name },
            // The detail is for an admin, on the dashboard.
            RequestPostContent::Failed { failure, .. } => PostContent::Failed {
                why: why(failure).into(),
            },
        },
        id: post.post_id,
        channel_id: post.channel_id,
        thread_key: post.thread_key,
        open_definition_id: post.open_definition_id,
        waiting_since_epoch_ms: post.waiting_since_epoch_ms,
    }
}

fn why(failure: RequestFailure) -> &'static str {
    match failure {
        RequestFailure::AgentUnavailable => {
            "No agent can take requests right now. An admin can see why on the TermLoop dashboard."
        }
        RequestFailure::AgentCouldNotStart | RequestFailure::SignInMissing => {
            "The agent could not start. An admin can see why on the TermLoop dashboard."
        }
        RequestFailure::AgentStopped | RequestFailure::ServerRestarted => {
            "The agent stopped before it had an answer."
        }
        RequestFailure::NoAnswer => "The agent ended without an answer it can post here.",
        RequestFailure::TimedOut => "The agent took too long.",
    }
}
