//! The daemon's side of Slack: it listens on one outgoing connection, hands
//! what people ask for to the requests, and posts what the requests have to
//! say. Without stored keys it does nothing at all.

mod builds;
mod delivery;
mod incoming;
mod listening;
mod requests;
#[cfg(test)]
pub(super) mod tests;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use termloop_contract::current::ProjectionTopic;
use termloop_core::CoreRuntime;
use termloop_core::slack::{SlackConnection, SlackLine, SlackLink, SlackSession};
use tokio::sync::{Notify, watch};

use super::AppState;
use super::core_lock::MonitoredMutex;
use super::invalidation::InvalidationRequest;
use requests::{CoreRequests, Requests};

/// How long to wait for Slack in each case. Only tests wait less.
#[derive(Clone, Copy)]
struct Pace {
    /// The first wait after a lost connection; it doubles up to `retry_max`.
    retry_first: Duration,
    retry_max: Duration,
    /// Until keys Slack refused are tried again: nobody has to press anything
    /// once the App is put right, and Slack is not asked in a loop.
    refused: Duration,
    /// Shorter connections than this do not count as good ones.
    steady: Duration,
    /// Between two looks for something to post.
    posts: Duration,
    /// Until a post is tried again when it is not known whether it arrived.
    unclear: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            retry_first: Duration::from_secs(2),
            retry_max: Duration::from_secs(5 * 60),
            refused: Duration::from_secs(10 * 60),
            steady: Duration::from_secs(60),
            posts: Duration::from_secs(5),
            unclear: Duration::from_secs(15),
        }
    }
}

struct Slack<R> {
    core: MonitoredMutex<CoreRuntime>,
    connection: SlackConnection,
    requests: Arc<R>,
    /// There may be something to post.
    posts_due: Arc<Notify>,
    /// `slack.status` answers something else now.
    status_changed: Arc<dyn Fn() + Send + Sync>,
    pace: Pace,
}

impl<R: Requests> Slack<R> {
    fn set_line(&self, session: &SlackSession, line: SlackLine) {
        if self.connection.set_line(session, line) {
            (self.status_changed)();
        }
    }

    fn set_in_channel(&self, session: &SlackSession, channel: &str, inside: bool) {
        if self.connection.set_in_channel(session, channel, inside) {
            (self.status_changed)();
        }
    }

    /// The links as they are at this moment.
    async fn links(&self, session: &SlackSession) -> Vec<SlackLink> {
        self.core.lock().await.slack_links_of(session).to_vec()
    }

    async fn link(&self, session: &SlackSession, channel: &str) -> Option<SlackLink> {
        self.core
            .lock()
            .await
            .slack_links_of(session)
            .iter()
            .find(|link| link.channel_id == channel)
            .cloned()
    }

    async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let mut changes = self.connection.changes();
        loop {
            changes.borrow_and_update();
            let session = self.connection.session();
            // Whatever is under way when the keys change or the daemon stops
            // is safe to drop: it is found again, or was never acknowledged.
            let work = async {
                match &session {
                    Some(session) => {
                        tokio::join!(
                            listening::run(&self, session),
                            delivery::run(&self, session)
                        );
                    }
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = work => {}
                changed = changes.changed() => if changed.is_err() { return },
                _ = shutdown.wait_for(|stopping| *stopping) => return,
            }
        }
    }
}

/// Tells clients to ask for `slack.status` again, and for the request flow,
/// which names the linked channels.
pub(super) fn publish_status(state: &AppState) {
    let _ = state.invalidation_requests.try_send(InvalidationRequest {
        topics: vec![ProjectionTopic::Project, ProjectionTopic::Playbook],
        state_revision: state.core_projection.state_revision(),
        observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
    });
}

pub(super) async fn run(state: AppState) {
    let connection = state.core.lock().await.slack_connection();
    let shutdown = state.resume_shutdown.clone();
    Slack {
        core: state.core.clone(),
        connection,
        requests: Arc::new(CoreRequests(state.clone())),
        posts_due: state.request_posts.clone(),
        status_changed: Arc::new(move || publish_status(&state)),
        pace: Pace::default(),
    }
    .run(shutdown)
    .await;
}
