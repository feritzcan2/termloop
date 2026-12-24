//! Posting what the requests have to say, each post once. Every post carries
//! its id in the thread, and the thread is read before anything is sent, so
//! an answer that got lost never leads to a second post.

use std::collections::HashSet;
use std::time::Duration;

use termloop_core::slack::{PostContent, SlackFailure, SlackPost, SlackSession, settled};
use tokio::time::{sleep, timeout};

use super::Slack;
use super::requests::{RequestPost, Requests};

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

/// Answers how long Slack wants no more posts, if it said so.
async fn post_all<R: Requests>(slack: &Slack<R>, session: &SlackSession) -> Option<Duration> {
    let now = termloop_platform::current_epoch_ms();
    // Posts of one thread stay in order: after one that waits, the rest do.
    let mut held = HashSet::new();
    for post in slack.requests.due_posts(now).await {
        let thread = (post.channel_id.clone(), post.thread_key.clone());
        if held.contains(&thread) {
            continue;
        }
        if slack.link(session, &post.channel_id).await.is_none() {
            // An admin took the channel away: nothing more is said there.
            slack.requests.failed(&post.id, None).await;
            continue;
        }
        let sent = post_once(
            slack,
            session,
            &post.channel_id,
            &post.thread_key,
            &post.id,
            &post.content,
        )
        .await;
        match sent {
            Ok(message_key) => {
                slack.set_in_channel(session, &post.channel_id, true);
                slack.requests.delivered(&post.id, &message_key).await;
            }
            Err(failure) => {
                held.insert(thread);
                if failure == SlackFailure::ChannelClosed {
                    slack.set_in_channel(session, &post.channel_id, false);
                }
                let retry_at = retry_at(slack, &post, &failure);
                slack.requests.failed(&post.id, retry_at).await;
                if let SlackFailure::RateLimited { retry_after } = failure {
                    return Some(retry_after);
                }
            }
        }
    }
    None
}

fn retry_at<R>(slack: &Slack<R>, post: &RequestPost, failure: &SlackFailure) -> Option<u64> {
    let now = termloop_platform::current_epoch_ms();
    let wait = match failure {
        SlackFailure::RateLimited { retry_after } => *retry_after,
        SlackFailure::Unreachable | SlackFailure::Unclear => slack.pace.unclear,
        SlackFailure::Rejected | SlackFailure::ScopeMissing(_) => slack.pace.refused,
        SlackFailure::ChannelClosed | SlackFailure::NotFound | SlackFailure::Refused => {
            if now.saturating_sub(post.created_at_epoch_ms) > CHANNEL_PATIENCE_MS {
                return None;
            }
            slack.pace.refused
        }
    };
    Some(now + wait.as_millis() as u64)
}

/// Says `content` in the thread unless it is there already, and takes the
/// buttons from every other definition. Answers the `ts` of its last message.
pub(super) async fn post_once<R: Requests>(
    slack: &Slack<R>,
    session: &SlackSession,
    channel: &str,
    thread: &str,
    post_id: &str,
    content: &PostContent,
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
            if mark.definition_id.is_none()
                || mark.definition_id.as_deref() == content.definition_id()
            {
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
