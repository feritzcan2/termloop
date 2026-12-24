//! Keeping one Socket Mode connection open. An envelope is acknowledged only
//! after its effect is durable or when it means nothing here; until then
//! Slack sends it again, and doing it twice changes nothing.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use termloop_core::slack::{
    SlackDown, SlackFailure, SlackFrame, SlackLine, SlackSession, SlackSocket, SlackSocketEnd,
    missing_scopes,
};
use tokio::time::{Instant, sleep, timeout};

use super::Slack;
use super::incoming::Listener;
use super::requests::Requests;

const HELLO_TIMEOUT: Duration = Duration::from_secs(15);
/// Envelopes that wait for the one under way.
const WAITING_MAX: usize = 500;

/// Something passing stood in the way: connect again and look for what was
/// missed. With how long Slack asked to wait, if it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Later(pub(super) Option<Duration>);

impl From<SlackFailure> for Later {
    fn from(failure: SlackFailure) -> Self {
        Self(match failure {
            SlackFailure::RateLimited { retry_after } => Some(retry_after),
            _ => None,
        })
    }
}

enum End {
    Socket(SlackSocketEnd),
    Later(Later),
}

pub(super) async fn run<R: Requests>(slack: &Slack<R>, session: &SlackSession) {
    let pace = slack.pace;
    let listener = Listener::new(slack, session);
    let mut wait = pace.retry_first;
    loop {
        let (down, pause) = match connect(slack, session).await {
            Ok(socket) => {
                slack.set_line(session, SlackLine::Connected);
                let since = Instant::now();
                let end = serve(&listener, socket).await;
                let steady = since.elapsed() >= pace.steady;
                if steady {
                    wait = pace.retry_first;
                }
                match end {
                    // Slack renews a connection every few hours.
                    End::Socket(SlackSocketEnd::Refresh) if steady => continue,
                    End::Socket(SlackSocketEnd::SwitchedOff) => {
                        (SlackDown::Unreachable, Some(pace.refused))
                    }
                    End::Later(Later(Some(asked))) => (SlackDown::RateLimited, Some(asked)),
                    _ => (SlackDown::Unreachable, None),
                }
            }
            Err(down) => down,
        };
        slack.set_line(session, SlackLine::Down(down));
        let pause = pause.unwrap_or_else(|| {
            let pause = termloop_platform::with_jitter(wait);
            wait = (wait * 2).min(pace.retry_max);
            pause
        });
        sleep(pause).await;
    }
}

/// A connection Slack has greeted, or what is wrong and how long to leave it
/// alone if that is known.
async fn connect<R: Requests>(
    slack: &Slack<R>,
    session: &SlackSession,
) -> Result<SlackSocket, (SlackDown, Option<Duration>)> {
    let refused = Some(slack.pace.refused);
    let down = |failure: SlackFailure| match failure {
        SlackFailure::Rejected => (SlackDown::TokenRejected, refused),
        SlackFailure::ScopeMissing(scope) => (
            SlackDown::ScopesMissing(scope.into_iter().collect()),
            refused,
        ),
        SlackFailure::RateLimited { retry_after } => (SlackDown::RateLimited, Some(retry_after)),
        SlackFailure::Refused => (SlackDown::Unreachable, refused),
        _ => (SlackDown::Unreachable, None),
    };
    let api = slack.connection.api();
    // The connection itself needs only the app-level key, so a bot key that
    // was taken back would go unnoticed.
    let identity = api.identity(&session.keys).await.map_err(down)?;
    if identity.workspace_id != session.workspace.id {
        return Err((SlackDown::TokenRejected, refused));
    }
    let missing = missing_scopes(&identity);
    if !missing.is_empty() {
        return Err((SlackDown::ScopesMissing(missing), refused));
    }
    let url = api
        .socket_url(&session.keys)
        .await
        .map_err(|failure| match failure {
            SlackFailure::ScopeMissing(_) => {
                down(SlackFailure::ScopeMissing(Some("connections:write".into())))
            }
            failure => down(failure),
        })?;
    let mut socket = SlackSocket::open(url).await.map_err(down)?;
    match timeout(HELLO_TIMEOUT, socket.next()).await {
        Ok(SlackFrame::Hello) => Ok(socket),
        Ok(SlackFrame::End(SlackSocketEnd::SwitchedOff)) => Err((SlackDown::Unreachable, refused)),
        _ => Err((SlackDown::Unreachable, None)),
    }
}

/// Answers the envelope to acknowledge, if it was one.
type Work<'a> = Pin<Box<dyn Future<Output = Result<Option<String>, Later>> + Send + 'a>>;

/// Does one thing at a time, in order, while the connection is kept alive.
/// What was missed comes before what is new.
async fn serve<R: Requests>(listener: &Listener<'_, R>, mut socket: SlackSocket) -> End {
    let mut waiting = VecDeque::new();
    let mut ending = false;
    let mut work: Option<Work<'_>> =
        Some(Box::pin(async { listener.catch_up().await.map(|()| None) }));
    loop {
        if work.is_none() {
            if let Some((id, kind, payload)) = waiting.pop_front() {
                work = Some(Box::pin(async move {
                    listener.envelope(kind, payload).await.map(|()| Some(id))
                }));
            } else if ending {
                socket.close().await;
                return End::Socket(SlackSocketEnd::Refresh);
            }
        }
        tokio::select! {
            done = async { work.as_mut().expect("there is work").await }, if work.is_some() => {
                work = None;
                match done {
                    Ok(Some(id)) => {
                        if !socket.acknowledge(&id).await {
                            return End::Socket(SlackSocketEnd::Lost);
                        }
                    }
                    Ok(None) => {}
                    Err(later) => {
                        socket.close().await;
                        return End::Later(later);
                    }
                }
            }
            frame = socket.next(), if !ending && waiting.len() < WAITING_MAX => match frame {
                SlackFrame::Hello => {}
                SlackFrame::Envelope { id, kind, payload } => {
                    waiting.push_back((id, kind, payload));
                }
                // Slack leaves a few seconds to finish what it already sent.
                SlackFrame::End(SlackSocketEnd::Refresh) => ending = true,
                SlackFrame::End(other) => return End::Socket(other),
            }
        }
    }
}
