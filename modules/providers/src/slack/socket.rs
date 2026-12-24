//! The outgoing WebSocket on which Slack sends events, "Socket Mode".

use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Bytes, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use zeroize::Zeroizing;

use super::{SlackApi, SlackFailure, SlackKeys};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
const PING_EVERY: Duration = Duration::from_secs(30);
/// Slack answers a ping at once; this long without a word is a dead line.
const SILENCE_MAX: Duration = Duration::from_secs(75);
const FRAME_MAX_BYTES: usize = 1024 * 1024;

/// Where to connect once. It holds a ticket, so it is never printed.
pub struct SlackSocketUrl(Zeroizing<String>);

impl std::fmt::Debug for SlackSocketUrl {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SlackSocketUrl(<redacted>)")
    }
}

/// Only Slack's own servers, and only encrypted.
fn is_slack_socket(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("wss://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    host.ends_with(".slack.com")
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
}

impl SlackApi {
    /// Asks for a new connection's address with the app-level key.
    pub async fn socket_url(&self, keys: &SlackKeys) -> Result<SlackSocketUrl, SlackFailure> {
        let answer = self.call(&keys.app, "apps.connections.open", &[]).await?;
        let url = answer.body["url"].as_str().unwrap_or_default();
        let known = if self.is_local() {
            url.starts_with("ws://127.0.0.1:")
        } else {
            is_slack_socket(url)
        };
        if !known {
            return Err(SlackFailure::Refused);
        }
        Ok(SlackSocketUrl(Zeroizing::new(url.to_owned())))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlackSocketEnd {
    /// Slack wants a new connection, as it does every few hours.
    Refresh,
    /// Socket Mode was switched off for the App.
    SwitchedOff,
    Lost,
}

/// What Slack sent. An envelope is acknowledged by its id.
pub enum SlackFrame {
    Hello,
    Envelope {
        id: String,
        kind: String,
        payload: Value,
    },
    End(SlackSocketEnd),
}

pub struct SlackSocket {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
    heard_at: Instant,
    ping_at: Instant,
}

impl SlackSocket {
    pub async fn open(url: SlackSocketUrl) -> Result<Self, SlackFailure> {
        let config = WebSocketConfig::default()
            .max_message_size(Some(FRAME_MAX_BYTES))
            .max_frame_size(Some(FRAME_MAX_BYTES));
        // The error may name the address, so nothing of it is kept.
        let (stream, _) = timeout(
            CONNECT_TIMEOUT,
            tokio_tungstenite::connect_async_with_config(url.0.as_str(), Some(config), true),
        )
        .await
        .map_err(|_| SlackFailure::Unreachable)?
        .map_err(|_| SlackFailure::Unreachable)?;
        let now = Instant::now();
        Ok(Self {
            stream,
            heard_at: now,
            ping_at: now + PING_EVERY,
        })
    }

    /// Waits for the next frame that means something. Cancel safe.
    pub async fn next(&mut self) -> SlackFrame {
        const LOST: SlackFrame = SlackFrame::End(SlackSocketEnd::Lost);
        loop {
            let silent_at = self.heard_at + SILENCE_MAX;
            let message = match timeout_at(self.ping_at.min(silent_at), self.stream.next()).await {
                Ok(Some(Ok(message))) => message,
                Ok(_) => return LOST,
                Err(_) if Instant::now() >= silent_at => return LOST,
                Err(_) => {
                    self.ping_at = Instant::now() + PING_EVERY;
                    if !self.send(Message::Ping(Bytes::new())).await {
                        return LOST;
                    }
                    continue;
                }
            };
            self.heard_at = Instant::now();
            match message {
                Message::Text(text) => {
                    if let Some(frame) = frame(text.as_str()) {
                        return frame;
                    }
                }
                Message::Close(_) => return LOST,
                _ => {}
            }
        }
    }

    /// Whether Slack was told; an envelope it was not told about comes again.
    pub async fn acknowledge(&mut self, id: &str) -> bool {
        self.send(Message::text(json!({ "envelope_id": id }).to_string()))
            .await
    }

    async fn send(&mut self, message: Message) -> bool {
        matches!(
            timeout(SEND_TIMEOUT, self.stream.send(message)).await,
            Ok(Ok(()))
        )
    }

    pub async fn close(mut self) {
        let _ = timeout(Duration::from_secs(2), self.stream.close(None)).await;
    }
}

fn frame(text: &str) -> Option<SlackFrame> {
    let mut value: Value = serde_json::from_str(text).ok()?;
    match value["type"].as_str()? {
        "hello" => Some(SlackFrame::Hello),
        "disconnect" => Some(SlackFrame::End(match value["reason"].as_str() {
            Some("link_disabled") => SlackSocketEnd::SwitchedOff,
            _ => SlackSocketEnd::Refresh,
        })),
        kind => Some(SlackFrame::Envelope {
            id: value["envelope_id"].as_str()?.to_owned(),
            kind: kind.to_owned(),
            payload: value["payload"].take(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_slacks_own_encrypted_socket_is_opened() {
        assert!(is_slack_socket(
            "wss://wss-primary.slack.com/link/?ticket=1"
        ));
        for url in [
            "ws://wss-primary.slack.com/link/",
            "wss://slack.com.evil.example/link/",
            "wss://evil.example/.slack.com",
            "wss://a@evil.example?.slack.com",
            "wss://user@wss.slack.com/",
            "https://wss.slack.com/",
        ] {
            assert!(!is_slack_socket(url), "{url}");
        }
    }

    /// The TLS stack is chosen at run time; a wrong set-up would panic.
    #[tokio::test]
    async fn an_encrypted_socket_that_fails_is_only_unreachable() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("wss://{}/?ticket=invented", listener.local_addr().unwrap());
        tokio::spawn(async move { drop(listener.accept().await) });
        let failure = SlackSocket::open(SlackSocketUrl(Zeroizing::new(url)))
            .await
            .err();
        assert_eq!(failure, Some(SlackFailure::Unreachable));
    }
}
