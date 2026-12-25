//! Slack, as a company's own Slack App: the few Web API calls TermLoop makes,
//! the Socket Mode connection it listens on, what Slack's messages mean, and
//! how TermLoop's own look there.
//!
//! Both keys travel only in the `Authorization` header. No failure, log or
//! `Debug` output holds a key, the socket's address, or anything a person
//! wrote.

#![forbid(unsafe_code)]

mod api;
mod app_manifest;
mod calls;
mod event;
mod keys;
mod percent;
mod render;
mod socket;

pub use api::{SlackApi, SlackFailure};
pub use app_manifest::{REQUIRED_SCOPES, create_app_url};
pub use calls::{SlackBody, SlackChannel, SlackIdentity, SlackPerson};
pub use event::{
    PostMark, SlackChoice, SlackClick, SlackEvent, SlackPost, plain_message, slack_ts_epoch_ms,
    slack_ts_micros,
};
pub use keys::{SlackKeys, SlackKeysMalformed, SlackStored, SlackWorkspace};
pub use render::{DefinitionContent, PostContent, settled};
pub use socket::{SlackFrame, SlackSocket, SlackSocketEnd, SlackSocketUrl};

#[cfg(test)]
mod tests;
