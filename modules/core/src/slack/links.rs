//! Which channels and people an admin can choose from, and the links.

use std::time::Duration;

use serde_json::{Value, json};
use termloop_domain::{SlackApprover, SlackLink, SlackLinkRefusal, valid_slack_id};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout_at};

use super::{SlackConnection, SlackRefusal, SlackSession, refuse, while_connected};
use crate::{CoreError, CoreRuntime, required_string, store_error};

const CHANNELS_ANSWERED_MAX: usize = 200;
const PEOPLE_ANSWERED_MAX: usize = 200;
const PEOPLE_ASKED_AT_ONCE: usize = 10;
/// Everything one list asks Slack.
const LIST_DEADLINE: Duration = Duration::from_secs(25);

pub struct SlackChannelList {
    connection: SlackConnection,
    session: SlackSession,
    query: String,
    /// Each linked channel and its Project.
    linked: Vec<(String, String)>,
}

pub struct SlackPeopleList {
    connection: SlackConnection,
    session: SlackSession,
    channel_id: String,
}

/// A link before Slack said that it can be.
pub struct SlackLinkCheck {
    connection: SlackConnection,
    session: SlackSession,
    project_id: String,
    channel_id: String,
    approver_ids: Vec<String>,
}

/// A link Slack knows the channel and the people of.
pub struct CheckedSlackLink {
    session: SlackSession,
    link: SlackLink,
}

fn slack_id_param(params: &Value, name: &str) -> Result<String, CoreError> {
    required_string(params, name).and_then(|id| {
        if valid_slack_id(&id) {
            Ok(id)
        } else {
            Err(CoreError::InvalidParams(name.into()))
        }
    })
}

impl CoreRuntime {
    fn slack_session(&self) -> Result<SlackSession, CoreError> {
        self.slack
            .session()
            .ok_or_else(|| refuse(SlackRefusal::NotConnected))
    }

    pub fn plan_slack_channels(&self, params: &Value) -> Result<SlackChannelList, CoreError> {
        let session = self.slack_session()?;
        Ok(SlackChannelList {
            linked: self
                .slack_links_of(&session)
                .iter()
                .map(|link| (link.channel_id.clone(), link.project_id.clone()))
                .collect(),
            connection: self.slack.clone(),
            session,
            query: params["query"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .trim_start_matches('#')
                .to_lowercase(),
        })
    }

    pub fn plan_slack_people(&self, params: &Value) -> Result<SlackPeopleList, CoreError> {
        Ok(SlackPeopleList {
            channel_id: slack_id_param(params, "channelId")?,
            connection: self.slack.clone(),
            session: self.slack_session()?,
        })
    }

    pub fn plan_slack_link(&self, params: &Value) -> Result<SlackLinkCheck, CoreError> {
        let project_id = required_string(params, "projectId")?;
        if !self
            .store
            .projects()
            .iter()
            .any(|project| project.id == project_id)
        {
            return Err(CoreError::NotFound);
        }
        let mut approver_ids = Vec::new();
        for id in params["approverIds"].as_array().into_iter().flatten() {
            let id = id.as_str().filter(|id| valid_slack_id(id));
            let id = id.ok_or_else(|| CoreError::InvalidParams("approverIds".into()))?;
            if !approver_ids.iter().any(|known| known == id) {
                approver_ids.push(id.to_owned());
            }
        }
        Ok(SlackLinkCheck {
            project_id,
            channel_id: slack_id_param(params, "channelId")?,
            approver_ids,
            connection: self.slack.clone(),
            session: self.slack_session()?,
        })
    }

    pub fn put_slack_link(&mut self, checked: CheckedSlackLink, now: u64) -> Result<(), CoreError> {
        let CheckedSlackLink { session, mut link } = checked;
        if !SlackConnection::is_current(&self.slack.live(), &session) {
            return Err(refuse(SlackRefusal::Changed));
        }
        link.linked_at_epoch_ms = now;
        let mut links = self.store.slack_links().clone();
        links
            .put(&session.workspace.id, link)
            .map_err(|refusal| match refusal {
                SlackLinkRefusal::ChannelTaken => refuse(SlackRefusal::ChannelTaken),
                SlackLinkRefusal::TooManyChannels => refuse(SlackRefusal::TooManyChannels),
                SlackLinkRefusal::Invalid => CoreError::InvalidParams("channelId".into()),
            })?;
        self.store
            .record_slack_links(&self.write_authority, links)
            .map(|_| ())
            .map_err(store_error)
    }

    pub fn remove_slack_link(&mut self, params: &Value) -> Result<(), CoreError> {
        let channel_id = slack_id_param(params, "channelId")?;
        let mut links = self.store.slack_links().clone();
        links.retain(|link| link.channel_id != channel_id);
        self.store
            .record_slack_links(&self.write_authority, links)
            .map(|_| ())
            .map_err(store_error)
    }
}

impl SlackChannelList {
    /// Asks Slack. Never call under the core lock.
    pub async fn execute(self) -> Result<Value, CoreError> {
        let deadline = Instant::now() + LIST_DEADLINE;
        let (channels, more) =
            timeout_at(deadline, self.connection.api.channels(&self.session.keys))
                .await
                .map_err(|_| refuse(SlackRefusal::Unreachable))?
                .map_err(|failure| refuse(while_connected(failure)))?;
        for (linked, _) in &self.linked {
            let inside = channels.iter().any(|channel| channel.id == *linked);
            if inside || !more {
                self.connection
                    .set_in_channel(&self.session, linked, inside);
            }
        }
        let mut found: Vec<_> = channels
            .into_iter()
            .filter(|channel| channel.name.to_lowercase().contains(&self.query))
            .collect();
        found.sort_by(|left, right| left.name.cmp(&right.name));
        let truncated = more || found.len() > CHANNELS_ANSWERED_MAX;
        let rows: Vec<_> = found
            .iter()
            .take(CHANNELS_ANSWERED_MAX)
            .map(|channel| {
                let mut row = json!({
                    "id": channel.id,
                    "name": channel.name,
                    "isPrivate": channel.private,
                });
                if let Some((_, project)) = self.linked.iter().find(|(id, _)| *id == channel.id) {
                    row["projectId"] = project.as_str().into();
                }
                row
            })
            .collect();
        Ok(json!({ "channels": rows, "truncated": truncated }))
    }
}

impl SlackPeopleList {
    /// Asks Slack about each member, some at once. When it stops answering,
    /// the list is what is known by then. Never call under the core lock.
    pub async fn execute(self) -> Result<Value, CoreError> {
        let deadline = Instant::now() + LIST_DEADLINE;
        let members = self
            .connection
            .api
            .members(&self.session.keys, &self.channel_id);
        let (mut members, more) = timeout_at(deadline, members)
            .await
            .map_err(|_| refuse(SlackRefusal::Unreachable))?
            .map_err(|failure| refuse(while_connected(failure)))?;
        let mut truncated = more || members.len() > PEOPLE_ANSWERED_MAX;
        members.truncate(PEOPLE_ANSWERED_MAX);
        let mut waiting = members.into_iter();
        let mut asking = JoinSet::new();
        let mut people = Vec::new();
        loop {
            while asking.len() < PEOPLE_ASKED_AT_ONCE {
                let Some(id) = waiting.next() else { break };
                let (connection, session) = (self.connection.clone(), self.session.clone());
                asking.spawn(async move { connection.person(&session, &id).await });
            }
            match timeout_at(deadline, asking.join_next()).await {
                Ok(None) => break,
                Ok(Some(Ok(Ok(person)))) if person.full_member => people.push(person),
                Ok(Some(Ok(Ok(_)))) => {}
                Ok(Some(_)) | Err(_) => {
                    truncated = true;
                    break;
                }
            }
        }
        people.sort_by_key(|person| person.name.to_lowercase());
        let rows: Vec<_> = people
            .iter()
            .map(|person| json!({ "id": person.id, "name": person.name }))
            .collect();
        Ok(json!({ "people": rows, "truncated": truncated }))
    }
}

impl SlackLinkCheck {
    /// Asks Slack whether the bot is in the channel and who the people are.
    /// Never call under the core lock.
    pub async fn execute(self) -> Result<CheckedSlackLink, CoreError> {
        let deadline = Instant::now() + LIST_DEADLINE;
        timeout_at(deadline, self.check())
            .await
            .unwrap_or(Err(SlackRefusal::Unreachable))
            .map_err(refuse)
    }

    async fn check(self) -> Result<CheckedSlackLink, SlackRefusal> {
        let (channels, _) = self
            .connection
            .api
            .channels(&self.session.keys)
            .await
            .map_err(while_connected)?;
        let channel = channels
            .into_iter()
            .find(|channel| channel.id == self.channel_id)
            .ok_or(SlackRefusal::ChannelNotVisible)?;
        if channel.shared_outside {
            return Err(SlackRefusal::ChannelShared);
        }
        let mut approvers = Vec::new();
        for id in &self.approver_ids {
            let person = self
                .connection
                .ask_for_person(&self.session, id)
                .await
                .map_err(while_connected)?;
            if !person.full_member {
                return Err(SlackRefusal::ApproverNotAllowed);
            }
            approvers.push(SlackApprover {
                id: person.id,
                name: person.name,
            });
        }
        self.connection
            .set_in_channel(&self.session, &channel.id, true);
        Ok(CheckedSlackLink {
            link: SlackLink {
                project_id: self.project_id,
                channel_id: channel.id,
                channel_name: channel.name,
                private: channel.private,
                approvers,
                linked_at_epoch_ms: 0,
            },
            session: self.session,
        })
    }
}
