//! The Web API calls TermLoop makes, each with a bounded answer.

use serde_json::Value;

use super::event::SlackPost;
use super::{PostMark, SlackApi, SlackFailure, SlackKeys, slack_ts_micros};

const NAME_MAX_CHARS: usize = 80;
const CHANNEL_PAGES_MAX: usize = 10;
const MEMBER_PAGES_MAX: usize = 5;
const THREAD_PAGES_MAX: usize = 15;
const PAGE: &str = "200";
/// The most Slack allows: a list can be asked for only 20 times a minute.
const CHANNEL_PAGE: &str = "999";

/// Whose bot key it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackIdentity {
    pub workspace_id: String,
    pub workspace_name: String,
    pub bot_user_id: String,
    pub bot_id: String,
    pub bot_name: String,
    /// `None` when Slack did not say.
    pub scopes: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackChannel {
    pub id: String,
    pub name: String,
    pub private: bool,
    pub archived: bool,
    pub bot_inside: bool,
    /// People of another organization read along.
    pub shared_outside: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackPerson {
    pub id: String,
    pub name: String,
    /// A human full member of the workspace: no bot, no guest, not
    /// deactivated or only invited, and of no other organization.
    pub full_member: bool,
}

/// One message as TermLoop sends it.
#[derive(Debug, Clone, PartialEq)]
pub struct SlackBody {
    /// For notifications; the blocks are what people see.
    pub text: String,
    pub blocks: Value,
    pub mark: Option<PostMark>,
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// One line without anything that acts on the text around it.
fn name(candidates: &[&Value]) -> Option<String> {
    candidates.iter().find_map(|candidate| {
        let cleaned = super::render::readable(candidate.as_str()?)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let cut: String = cleaned.chars().take(NAME_MAX_CHARS).collect();
        Some(cut.trim().to_owned()).filter(|name| !name.is_empty())
    })
}

fn channel_of(channel: &Value) -> Option<SlackChannel> {
    Some(SlackChannel {
        id: text(&channel["id"])?,
        name: name(&[&channel["name"]])?,
        private: channel["is_private"] == true,
        archived: channel["is_archived"] == true,
        bot_inside: channel["is_member"] == true,
        shared_outside: channel["is_ext_shared"] == true
            || channel["is_pending_ext_shared"] == true,
    })
}

fn next_cursor(body: &Value) -> Option<String> {
    text(&body["response_metadata"]["next_cursor"])
}

impl SlackApi {
    pub async fn identity(&self, keys: &SlackKeys) -> Result<SlackIdentity, SlackFailure> {
        let answer = self.call(&keys.bot, "auth.test", &[]).await?;
        let body = &answer.body;
        // An App installed for a whole organization belongs to no workspace.
        if body["is_enterprise_install"] == true {
            return Err(SlackFailure::Refused);
        }
        let scopes = answer
            .headers
            .get("x-oauth-scopes")
            .and_then(|value| value.to_str().ok())
            .map(|scopes| {
                scopes
                    .split(',')
                    .map(|scope| scope.trim().to_owned())
                    .collect()
            });
        (|| {
            Some(SlackIdentity {
                workspace_id: text(&body["team_id"])?,
                workspace_name: name(&[&body["team"]])?,
                bot_user_id: text(&body["user_id"])?,
                bot_id: text(&body["bot_id"])?,
                bot_name: name(&[&body["user"]])?,
                scopes,
            })
        })()
        .ok_or(SlackFailure::Refused)
    }

    /// The App a bot belongs to, if Slack says.
    pub async fn app_of_bot(
        &self,
        keys: &SlackKeys,
        bot_id: &str,
    ) -> Result<Option<String>, SlackFailure> {
        let answer = self
            .call(&keys.bot, "bots.info", &[("bot", bot_id)])
            .await?;
        Ok(text(&answer.body["bot"]["app_id"]))
    }

    /// The workspace's public channels and the private ones the bot was
    /// invited to, without archived ones, and whether there are more.
    pub async fn channels(
        &self,
        keys: &SlackKeys,
    ) -> Result<(Vec<SlackChannel>, bool), SlackFailure> {
        let mut channels = Vec::new();
        let mut cursor = String::new();
        for _ in 0..CHANNEL_PAGES_MAX {
            let fields = [
                ("types", "public_channel,private_channel"),
                ("exclude_archived", "true"),
                ("limit", CHANNEL_PAGE),
                ("cursor", &cursor),
            ];
            let body = match self.call(&keys.bot, "conversations.list", &fields).await {
                Ok(answer) => answer.body,
                // Some of them are better than none.
                Err(SlackFailure::RateLimited { .. }) if !channels.is_empty() => break,
                Err(failure) => return Err(failure),
            };
            let page = body["channels"].as_array().into_iter().flatten();
            channels.extend(
                page.filter_map(channel_of).filter(|channel| {
                    !channel.archived && (!channel.private || channel.bot_inside)
                }),
            );
            match next_cursor(&body) {
                Some(next) => cursor = next,
                None => return Ok((channels, false)),
            }
        }
        Ok((channels, true))
    }

    /// One channel; a private one only when the bot is in it.
    pub async fn channel(&self, keys: &SlackKeys, id: &str) -> Result<SlackChannel, SlackFailure> {
        let answer = self
            .call(&keys.bot, "conversations.info", &[("channel", id)])
            .await?;
        channel_of(&answer.body["channel"])
            .filter(|channel| channel.id == id)
            .ok_or(SlackFailure::Refused)
    }

    /// Puts the bot into a public channel; nothing changes when it is there.
    pub async fn join(&self, keys: &SlackKeys, channel: &str) -> Result<(), SlackFailure> {
        self.call(&keys.bot, "conversations.join", &[("channel", channel)])
            .await
            .map(|_| ())
    }

    /// The ids of everybody in a channel, and whether there are more.
    pub async fn members(
        &self,
        keys: &SlackKeys,
        channel: &str,
    ) -> Result<(Vec<String>, bool), SlackFailure> {
        let mut members = Vec::new();
        let mut cursor = String::new();
        for _ in 0..MEMBER_PAGES_MAX {
            let answer = self
                .call(
                    &keys.bot,
                    "conversations.members",
                    &[("channel", channel), ("limit", PAGE), ("cursor", &cursor)],
                )
                .await?;
            members.extend(
                answer.body["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(text),
            );
            match next_cursor(&answer.body) {
                Some(next) => cursor = next,
                None => return Ok((members, false)),
            }
        }
        Ok((members, true))
    }

    pub async fn person(
        &self,
        keys: &SlackKeys,
        workspace_id: &str,
        id: &str,
    ) -> Result<SlackPerson, SlackFailure> {
        let answer = self.call(&keys.bot, "users.info", &[("user", id)]).await?;
        let user = &answer.body["user"];
        let any = |flags: &[&str]| flags.iter().any(|flag| user[*flag] == true);
        // On Enterprise Grid somebody can be a member of several workspaces.
        let of_workspace = user["team_id"] == workspace_id
            || [&user["teams"], &user["enterprise_user"]["teams"]]
                .iter()
                .filter_map(|teams| teams.as_array())
                .flatten()
                .any(|team| team == workspace_id);
        Ok(SlackPerson {
            id: id.to_owned(),
            name: name(&[
                &user["profile"]["display_name"],
                &user["profile"]["real_name"],
                &user["real_name"],
                &user["name"],
            ])
            .unwrap_or_else(|| "Somebody".into()),
            full_member: user["id"] == id
                && id != "USLACKBOT"
                && of_workspace
                && !any(&[
                    "deleted",
                    "is_bot",
                    "is_workflow_bot",
                    "is_connector_bot",
                    "is_restricted",
                    "is_ultra_restricted",
                    "is_stranger",
                    "is_invited_user",
                ]),
        })
    }

    /// The messages of a thread after `oldest`, oldest first, and whether
    /// that is all of them.
    pub async fn thread(
        &self,
        keys: &SlackKeys,
        channel: &str,
        thread_ts: &str,
        oldest: Option<&str>,
    ) -> Result<(Vec<SlackPost>, bool), SlackFailure> {
        let after = oldest.and_then(slack_ts_micros).unwrap_or(0);
        let mut posts: Vec<SlackPost> = Vec::new();
        let mut cursor = String::new();
        for _ in 0..THREAD_PAGES_MAX {
            let answer = self
                .call(
                    &keys.bot,
                    "conversations.replies",
                    &[
                        ("channel", channel),
                        ("ts", thread_ts),
                        ("oldest", oldest.unwrap_or("0")),
                        ("include_all_metadata", "true"),
                        ("limit", PAGE),
                        ("cursor", &cursor),
                    ],
                )
                .await?;
            for post in messages(&answer.body) {
                // Slack repeats a thread's first message on every page.
                if slack_ts_micros(&post.ts) > Some(after)
                    && !posts.iter().any(|known| known.ts == post.ts)
                {
                    posts.push(post);
                }
            }
            match next_cursor(&answer.body) {
                Some(next) => cursor = next,
                None => {
                    posts.sort_by_key(|post| slack_ts_micros(&post.ts));
                    return Ok((posts, true));
                }
            }
        }
        posts.sort_by_key(|post| slack_ts_micros(&post.ts));
        Ok((posts, false))
    }

    /// The newest 200 messages of a channel, oldest first, without answers in
    /// threads.
    pub async fn newest_messages(
        &self,
        keys: &SlackKeys,
        channel: &str,
    ) -> Result<Vec<SlackPost>, SlackFailure> {
        let answer = self
            .call(
                &keys.bot,
                "conversations.history",
                &[("channel", channel), ("limit", PAGE)],
            )
            .await?;
        let mut posts: Vec<_> = messages(&answer.body).collect();
        posts.sort_by_key(|post| slack_ts_micros(&post.ts));
        Ok(posts)
    }

    /// Sends one message and answers its `ts`.
    pub async fn post(
        &self,
        keys: &SlackKeys,
        channel: &str,
        thread_ts: &str,
        body: &SlackBody,
    ) -> Result<String, SlackFailure> {
        let (blocks, metadata) = (body.blocks.to_string(), metadata(body));
        let answer = self
            .call(
                &keys.bot,
                "chat.postMessage",
                &[
                    ("channel", channel),
                    ("thread_ts", thread_ts),
                    ("text", &body.text),
                    ("blocks", &blocks),
                    ("metadata", &metadata),
                    ("parse", "none"),
                    ("link_names", "false"),
                    ("unfurl_links", "false"),
                    ("unfurl_media", "false"),
                ],
            )
            .await?;
        // It was sent; without a name for it the thread is read again.
        text(&answer.body["ts"]).ok_or(SlackFailure::Unclear)
    }

    /// Replaces one of the bot's own messages.
    pub async fn update(
        &self,
        keys: &SlackKeys,
        channel: &str,
        ts: &str,
        body: &SlackBody,
    ) -> Result<(), SlackFailure> {
        let (blocks, metadata) = (body.blocks.to_string(), metadata(body));
        self.call(
            &keys.bot,
            "chat.update",
            &[
                ("channel", channel),
                ("ts", ts),
                ("text", &body.text),
                ("blocks", &blocks),
                ("metadata", &metadata),
                ("parse", "none"),
                ("link_names", "false"),
            ],
        )
        .await
        .map(|_| ())
    }

    /// One line only `user` sees. `line` is TermLoop's own fixed text.
    pub async fn whisper(
        &self,
        keys: &SlackKeys,
        channel: &str,
        thread_ts: Option<&str>,
        user: &str,
        line: &str,
    ) -> Result<(), SlackFailure> {
        let line = super::render::escape(line);
        let mut fields = vec![
            ("channel", channel),
            ("user", user),
            ("text", line.as_str()),
            ("parse", "none"),
            ("link_names", "false"),
        ];
        if let Some(thread) = thread_ts {
            fields.push(("thread_ts", thread));
        }
        self.call(&keys.bot, "chat.postEphemeral", &fields)
            .await
            .map(|_| ())
    }

    pub async fn permalink(
        &self,
        keys: &SlackKeys,
        channel: &str,
        ts: &str,
    ) -> Result<Option<String>, SlackFailure> {
        let answer = self
            .call(
                &keys.bot,
                "chat.getPermalink",
                &[("channel", channel), ("message_ts", ts)],
            )
            .await?;
        Ok(text(&answer.body["permalink"]).filter(|link| {
            link.len() <= 512
                && link.bytes().all(|byte| byte.is_ascii_graphic())
                && link
                    .strip_prefix("https://")
                    .and_then(|rest| rest.split('/').next())
                    .is_some_and(|host| host.ends_with(".slack.com") && !host.contains('@'))
        }))
    }
}

fn metadata(body: &SlackBody) -> String {
    body.mark
        .as_ref()
        .map(|mark| mark.to_metadata().to_string())
        .unwrap_or_default()
}

fn messages(body: &Value) -> impl Iterator<Item = SlackPost> + '_ {
    body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(SlackPost::parse)
}
