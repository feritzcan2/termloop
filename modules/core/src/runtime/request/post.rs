//! What a request's thread is still to be told. A post is written together
//! with the change it tells of, so none is lost, and those of one thread go
//! out in order: a later one waits until the one before is settled.

use termloop_domain::{
    RequestAuthor, RequestBuildNews, RequestDefinition, RequestFailure, RequestPerson,
    RequestPostKind, RequestRecord,
};

use crate::{CoreError, CoreRuntime};

/// One post, for the channel to write in its own way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueRequestPost {
    pub post_id: String,
    pub request_id: String,
    pub project_id: String,
    pub channel_id: String,
    pub thread_key: String,
    pub content: RequestPostContent,
    /// The definition nobody replaced or decided on yet, if there is one.
    pub open_definition_id: Option<String>,
    /// The request's last change: it has waited at least that long.
    pub waiting_since_epoch_ms: u64,
}

/// Untrusted text throughout: of people, or of an agent that read what
/// anyone may have written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestPostContent {
    Reply {
        /// The agent, or an admin who wrote at the dashboard.
        author: RequestAuthor,
        text: String,
        questions: Vec<String>,
        started_over: bool,
        /// The definition the thread has already can be approved again: to be
        /// said with the reply, without a second copy of it.
        definition_stands: bool,
    },
    Definition {
        definition: RequestDefinition,
        /// Who builds it, and on which branch, as soon as it is approved.
        /// Whoever approves has to be told.
        builds: Option<(String, String)>,
    },
    Approved {
        definition: RequestDefinition,
        by: RequestPerson,
    },
    Cancelled {
        by: RequestPerson,
    },
    Failed {
        failure: RequestFailure,
        detail: Option<String>,
    },
    /// Of the work the approval started.
    Build {
        news: RequestBuildNews,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestPostRetry {
    At(u64),
    /// It never goes out, and those after it do not wait for it.
    Never,
}

impl CoreRuntime {
    /// The next post of every thread that may go out now, oldest activity
    /// first. The same ones are due until each is reported as delivered or
    /// failed, so the caller asks again only after that.
    pub fn due_request_posts(&self, now: u64) -> Vec<DueRequestPost> {
        let mut requests = self
            .store
            .requests()
            .iter()
            .filter(|request| {
                request
                    .posts
                    .first()
                    .is_some_and(|post| post.retry_at_epoch_ms.is_none_or(|at| now >= at))
            })
            .collect::<Vec<_>>();
        requests.sort_by_key(|request| request.updated_at_epoch_ms);
        requests
            .into_iter()
            .filter_map(|request| {
                let post = request.posts.first()?;
                Some(DueRequestPost {
                    post_id: post.id.clone(),
                    request_id: request.id.clone(),
                    project_id: request.project_id.clone(),
                    channel_id: request.thread.channel_id.clone(),
                    thread_key: request.thread.thread_key.clone(),
                    content: content(request, &post.kind)?,
                    open_definition_id: request
                        .open_definition()
                        .map(|definition| definition.id.clone()),
                    waiting_since_epoch_ms: request.updated_at_epoch_ms,
                })
            })
            .collect()
    }

    /// It is in the thread, as `message_key`. Reporting it again, or after
    /// its request is gone, changes nothing.
    pub fn request_post_delivered(
        &mut self,
        post_id: &str,
        message_key: &str,
    ) -> Result<(), CoreError> {
        let Some(mut request) = self.request_of_post(post_id) else {
            return Ok(());
        };
        request.settle_post(post_id, Some(message_key.to_owned()));
        self.keep_request(request)
    }

    pub fn request_post_failed(
        &mut self,
        post_id: &str,
        retry: RequestPostRetry,
    ) -> Result<(), CoreError> {
        let Some(mut request) = self.request_of_post(post_id) else {
            return Ok(());
        };
        match retry {
            RequestPostRetry::Never => {
                request.settle_post(post_id, None);
            }
            RequestPostRetry::At(at) => {
                for post in request.posts.iter_mut().filter(|post| post.id == post_id) {
                    post.retry_at_epoch_ms = Some(at);
                }
            }
        }
        self.keep_request(request)
    }

    fn request_of_post(&self, post_id: &str) -> Option<RequestRecord> {
        self.store
            .requests()
            .iter()
            .find(|request| request.posts.iter().any(|post| post.id == post_id))
            .cloned()
    }
}

/// Every kind finds what it tells of: a record keeps that as long as the
/// post waits.
fn content(request: &RequestRecord, kind: &RequestPostKind) -> Option<RequestPostContent> {
    Some(match kind {
        RequestPostKind::Reply { message_id } => {
            let message = request
                .messages
                .iter()
                .find(|message| message.id == *message_id)?;
            RequestPostContent::Reply {
                author: message.author.clone(),
                text: message.text.clone(),
                questions: message.questions.clone(),
                started_over: message.started_over,
                definition_stands: request.leaves_definition_standing(message),
            }
        }
        RequestPostKind::Definition { .. } => RequestPostContent::Definition {
            definition: request.definition.clone()?,
            builds: request
                .build
                .as_ref()
                .map(|build| (build.team_agent_name.clone(), build.base_branch.clone())),
        },
        RequestPostKind::Build { news } => RequestPostContent::Build { news: news.clone() },
        RequestPostKind::Approved => RequestPostContent::Approved {
            definition: request.definition.clone()?,
            by: request.definition.as_ref()?.decided_by.clone()?,
        },
        RequestPostKind::Cancelled { by } => RequestPostContent::Cancelled { by: by.clone() },
        RequestPostKind::Failed => RequestPostContent::Failed {
            failure: request.failure?,
            detail: request.detail.clone(),
        },
    })
}
