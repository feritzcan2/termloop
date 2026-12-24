//! Posting what the requests have to say, each post once. Every post carries
//! its id in the thread, and the thread is read before anything is sent, so
//! an answer that got lost never leads to a second post.

use std::collections::HashSet;
use std::time::Duration;

use termloop_core::RequestPostRetry;
use termloop_core::slack::{PostContent, SlackFailure, SlackPost, SlackSession, settled};
use tokio::time::{sleep, timeout};

use super::Slack;
use super::requests::{Requests, ThreadPost};

/// How long a post waits for a channel the bot cannot use to open again.
const CHANNEL_PATIENCE_MS: u64 = 24 * 60 * 60 * 1_000;

pub(super) async fn run<R: Requests>(slack: &Slack<R>, session: &SlackSession) {
    loop {
        if let Some(pause) = post_all(slack, session).await {
            sleep(pause).await;
        }
        let _ = timeout(slack.pace.posts, slack.posts_due.notified()).await;
    }
}

/// Says what is due, one post after the other; a thread's next one is due
/// once the one before is reported. Answers how long Slack wants no more
/// posts, if it said so.
async fn post_all<R: Requests>(slack: &Slack<R>, session: &SlackSession) -> Option<Duration> {
    // One look at each: what cannot even be reported is not tried in a loop.
    let mut seen = HashSet::new();
    loop {
        let now = termloop_platform::current_epoch_ms();
        let due = slack.requests.due_posts(now).await;
        let post = due.into_iter().find(|post| !seen.contains(&post.id))?;
        seen.insert(post.id.clone());
        if slack.link(session, &post.channel_id).await.is_none() {
            // An admin took the channel away: nothing more is said there.
            let _ = slack
                .requests
                .failed(&post.id, RequestPostRetry::Never)
                .await;
            continue;
        }
        let sent = post_once(
            slack,
            session,
            (&post.channel_id, &post.thread_key),
            &post.id,
            &post.content,
            post.open_definition_id.as_deref(),
        )
        .await;
        match sent {
            Ok(message_key) => {
                slack.set_in_channel(session, &post.channel_id, true);
                let _ = slack.requests.delivered(&post.id, &message_key).await;
            }
            Err(failure) => {
                if failure == SlackFailure::ChannelClosed {
                    slack.set_in_channel(session, &post.channel_id, false);
                }
                let retry = retry(slack, &post, &failure);
                let _ = slack.requests.failed(&post.id, retry).await;
                if let SlackFailure::RateLimited { retry_after } = failure {
                    return Some(retry_after);
                }
            }
        }
    }
}

fn retry<R>(slack: &Slack<R>, post: &ThreadPost, failure: &SlackFailure) -> RequestPostRetry {
    let now = termloop_platform::current_epoch_ms();
    let wait = match failure {
        SlackFailure::RateLimited { retry_after } => *retry_after,
        SlackFailure::Unreachable | SlackFailure::Unclear => slack.pace.unclear,
        SlackFailure::Rejected | SlackFailure::ScopeMissing(_) => slack.pace.refused,
        SlackFailure::ChannelClosed | SlackFailure::NotFound | SlackFailure::Refused => {
            if now.saturating_sub(post.waiting_since_epoch_ms) > CHANNEL_PATIENCE_MS {
                return RequestPostRetry::Never;
            }
            slack.pace.refused
        }
    };
    RequestPostRetry::At(now + wait.as_millis() as u64)
}

/// Says `content` in the thread `(channel, ts)` unless it is there already,
/// and takes the buttons from every definition but the open one. Answers the
/// `ts` of its last message.
pub(super) async fn post_once<R: Requests>(
    slack: &Slack<R>,
    session: &SlackSession,
    (channel, thread): (&str, &str),
    post_id: &str,
    content: &PostContent,
    open_definition: Option<&str>,
) -> Result<String, SlackFailure> {
    let (api, keys) = (slack.connection.api(), &session.keys);
    let (posts, whole) = api.thread(keys, channel, thread, None).await?;
    // Too long to know whether it is there: saying nothing beats twice.
    if !whole {
        return Err(SlackFailure::Refused);
    }
    let own: Vec<(&SlackPost, _)> = posts
        .iter()
        .filter(|post| post.user.as_deref() == Some(&session.workspace.bot_user_id))
        .filter_map(|post| Some((post, post.mark.as_ref()?)))
        .collect();
    if !matches!(content, PostContent::Notice(_)) {
        for (post, mark) in &own {
            if mark.definition_id.is_none() || mark.definition_id.as_deref() == open_definition {
                continue;
            }
            if let Some(body) = settled(&post.blocks, mark, &content.closing_line())
                && let Err(failure) = api.update(keys, channel, &post.ts, &body).await
                && failure.is_passing()
            {
                return Err(failure);
            }
        }
    }
    let mut last = None;
    for body in content.messages(post_id) {
        let there = own.iter().find(|(_, mark)| {
            body.mark
                .as_ref()
                .is_some_and(|wanted| wanted.post_id == mark.post_id && wanted.part == mark.part)
        });
        last = Some(match there {
            Some((post, _)) => post.ts.clone(),
            None => api.post(keys, channel, thread, &body).await?,
        });
    }
    last.ok_or(SlackFailure::Refused)
}
