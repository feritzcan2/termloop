//! Which Slack channels ask for work in which Project, and who may approve
//! there. Holds no secret: the keys are never part of durable state.

pub const SLACK_CHANNELS_PER_PROJECT_MAX: usize = 5;
pub const SLACK_LINKS_MAX: usize = 1_000;
pub const SLACK_APPROVERS_MAX: usize = 20;
pub const SLACK_NAME_MAX_CHARS: usize = 80;
/// How far back a missed mention still starts a request.
pub const SLACK_MISSED_MAX_MS: u64 = 24 * 60 * 60 * 1_000;
const TURNED_DOWN_MAX: usize = 200;

/// Slack's own name for a workspace, channel, person, bot or App: capital
/// letters and digits.
pub fn valid_slack_id(id: &str) -> bool {
    (2..=32).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.chars().count() <= SLACK_NAME_MAX_CHARS
        && crate::first_unsafe_display_character(name).is_none()
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SlackApprover {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SlackLink {
    pub project_id: String,
    pub channel_id: String,
    pub channel_name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
    /// Nobody: only an admin on the dashboard approves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvers: Vec<SlackApprover>,
    /// A mention from before never starts anything.
    pub linked_at_epoch_ms: u64,
    /// The Slack times of messages that were answered with a no, for as long
    /// as they could be found again: they must not start anything later.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turned_down: Vec<String>,
}

/// Slack's name for a message in its channel, `seconds.micros`, as the time.
fn message_epoch_ms(key: &str) -> Option<u64> {
    let (seconds, micros) = key.split_once('.')?;
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    if seconds.len() > 12 || micros.len() != 6 || !digits(seconds) || !digits(micros) {
        return None;
    }
    Some(seconds.parse::<u64>().ok()? * 1_000 + micros.parse::<u64>().ok()? / 1_000)
}

/// Every link, all of one workspace: a channel means nothing in another.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SlackLinks {
    pub workspace_id: String,
    pub links: Vec<SlackLink>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlackLinkRefusal {
    /// The channel belongs to another Project.
    ChannelTaken,
    TooManyChannels,
    Invalid,
}

impl SlackLinks {
    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    pub fn is_valid(&self) -> bool {
        if self.is_empty() {
            return self.workspace_id.is_empty();
        }
        let mut channels = std::collections::HashSet::new();
        let mut per_project = std::collections::HashMap::<&str, usize>::new();
        valid_slack_id(&self.workspace_id)
            && self.links.len() <= SLACK_LINKS_MAX
            && self.links.iter().all(|link| {
                let count = per_project.entry(&link.project_id).or_default();
                *count += 1;
                *count <= SLACK_CHANNELS_PER_PROJECT_MAX
                    && channels.insert(&link.channel_id)
                    && link.is_valid()
            })
    }

    /// The links of `workspace_id`; none when they are another workspace's.
    pub fn of_workspace(&self, workspace_id: &str) -> &[SlackLink] {
        if self.workspace_id == workspace_id {
            &self.links
        } else {
            &[]
        }
    }

    /// Why this channel cannot be linked to this Project, whatever Slack says.
    pub fn refusal(
        &self,
        workspace_id: &str,
        project_id: &str,
        channel_id: &str,
    ) -> Option<SlackLinkRefusal> {
        let links = self.of_workspace(workspace_id);
        if let Some(known) = links.iter().find(|link| link.channel_id == channel_id) {
            return (known.project_id != project_id).then_some(SlackLinkRefusal::ChannelTaken);
        }
        let of_project = links.iter().filter(|link| link.project_id == project_id);
        (of_project.count() >= SLACK_CHANNELS_PER_PROJECT_MAX || links.len() >= SLACK_LINKS_MAX)
            .then_some(SlackLinkRefusal::TooManyChannels)
    }

    /// Remembers that a message was answered with a no.
    pub fn turn_down(&mut self, channel_id: &str, message_key: &str, now: u64) {
        if message_epoch_ms(message_key).is_none() {
            return;
        }
        if let Some(link) = self
            .links
            .iter_mut()
            .find(|link| link.channel_id == channel_id)
            && !link.has_turned_down(message_key)
        {
            link.turned_down.push(message_key.to_owned());
            // Slack's times have one length, so they sort as text.
            link.turned_down.sort();
            let oldest = now.saturating_sub(SLACK_MISSED_MAX_MS);
            link.turned_down
                .retain(|key| message_epoch_ms(key).is_some_and(|at| at >= oldest));
            // The one that no longer fits, and all before it, count as from
            // before the link.
            while link.turned_down.len() > TURNED_DOWN_MAX {
                let at = message_epoch_ms(&link.turned_down.remove(0)).unwrap_or(0) + 1;
                link.linked_at_epoch_ms = link.linked_at_epoch_ms.max(at);
            }
        }
    }

    /// Adds a link, or changes the one that channel has with the same
    /// Project. Links of another workspace are dropped.
    pub fn put(&mut self, workspace_id: &str, mut link: SlackLink) -> Result<(), SlackLinkRefusal> {
        if let Some(refusal) = self.refusal(workspace_id, &link.project_id, &link.channel_id) {
            return Err(refusal);
        }
        let mut next = Self {
            workspace_id: workspace_id.to_owned(),
            links: self.of_workspace(workspace_id).to_vec(),
        };
        match next
            .links
            .iter_mut()
            .find(|known| known.channel_id == link.channel_id)
        {
            Some(known) => {
                link.linked_at_epoch_ms = known.linked_at_epoch_ms;
                link.turned_down = std::mem::take(&mut known.turned_down);
                *known = link;
            }
            None => next.links.push(link),
        }
        if !next.is_valid() {
            return Err(SlackLinkRefusal::Invalid);
        }
        *self = next;
        Ok(())
    }

    /// Keeps the links `keep` wants.
    pub fn retain(&mut self, keep: impl FnMut(&SlackLink) -> bool) {
        self.links.retain(keep);
        if self.links.is_empty() {
            self.workspace_id.clear();
        }
    }
}

impl SlackLink {
    fn is_valid(&self) -> bool {
        let mut people = std::collections::HashSet::new();
        valid_slack_id(&self.channel_id)
            && valid_name(&self.channel_name)
            && self.turned_down.len() <= TURNED_DOWN_MAX
            && self
                .turned_down
                .iter()
                .all(|key| message_epoch_ms(key).is_some())
            && self.approvers.len() <= SLACK_APPROVERS_MAX
            && self.approvers.iter().all(|person| {
                valid_slack_id(&person.id) && valid_name(&person.name) && people.insert(&person.id)
            })
    }

    pub fn has_turned_down(&self, message_key: &str) -> bool {
        self.turned_down.iter().any(|key| key == message_key)
    }

    pub fn may_approve(&self, person_id: &str) -> bool {
        self.approvers.iter().any(|person| person.id == person_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(project: &str, channel: &str) -> SlackLink {
        SlackLink {
            project_id: project.into(),
            channel_id: channel.into(),
            channel_name: "payments".into(),
            private: false,
            approvers: vec![SlackApprover {
                id: "U1".into(),
                name: "Dana".into(),
            }],
            linked_at_epoch_ms: 5,
            turned_down: vec![],
        }
    }

    #[test]
    fn a_channel_has_one_project_and_a_project_five_channels() {
        let mut links = SlackLinks::default();
        assert!(links.is_valid());
        for number in 0..SLACK_CHANNELS_PER_PROJECT_MAX {
            links.put("T1", link("p1", &format!("C{number}"))).unwrap();
        }
        assert_eq!(
            links.put("T1", link("p1", "C9")),
            Err(SlackLinkRefusal::TooManyChannels)
        );
        assert_eq!(
            links.put("T1", link("p2", "C0")),
            Err(SlackLinkRefusal::ChannelTaken)
        );
        // Changing one keeps the time from which the channel is looked at.
        let changed = SlackLink {
            approvers: vec![],
            linked_at_epoch_ms: 9,
            ..link("p1", "C0")
        };
        links.turn_down("C0", "1700000000.000100", 1_700_000_000_000);
        links.put("T1", changed).unwrap();
        assert!(links.links[0].has_turned_down("1700000000.000100"));
        assert_eq!(links.links.len(), SLACK_CHANNELS_PER_PROJECT_MAX);
        assert_eq!(links.links[0].linked_at_epoch_ms, 5);
        assert!(!links.links[0].may_approve("U1") && links.links[1].may_approve("U1"));
    }

    #[test]
    fn messages_turned_down_are_kept_for_a_day_and_never_too_many() {
        let mut links = SlackLinks::default();
        links.put("T1", link("p1", "C1")).unwrap();
        let start = 1_700_000_000;
        let turn_down = |links: &mut SlackLinks, second: u64| {
            links.turn_down("C1", &format!("{second}.000000"), second * 1_000);
        };
        for second in 0..=TURNED_DOWN_MAX as u64 {
            turn_down(&mut links, start + second);
            turn_down(&mut links, start + second);
        }
        // The first one fits no more and counts as from before the link.
        assert_eq!(links.links[0].turned_down.len(), TURNED_DOWN_MAX);
        assert!(!links.links[0].has_turned_down(&format!("{start}.000000")));
        assert!(links.links[0].linked_at_epoch_ms > start * 1_000);
        assert!(links.links[0].linked_at_epoch_ms < (start + 1) * 1_000);
        links.turn_down("C1", "anything", start * 1_000);
        links.turn_down("C2", &format!("{start}.000000"), start * 1_000);
        assert!(links.is_valid());
        turn_down(&mut links, start + 2 * 24 * 60 * 60);
        assert_eq!(links.links[0].turned_down.len(), 1);
    }

    #[test]
    fn links_never_carry_over_to_another_workspace() {
        let mut links = SlackLinks::default();
        links.put("T1", link("p1", "C1")).unwrap();
        assert!(links.of_workspace("T2").is_empty());
        links.put("T2", link("p2", "C1")).unwrap();
        assert!(links.of_workspace("T1").is_empty());
        assert_eq!(links.of_workspace("T2").len(), 1);
        links.retain(|_| false);
        assert_eq!(links, SlackLinks::default());
    }

    #[test]
    fn what_slack_would_never_name_is_refused() {
        let mut links = SlackLinks::default();
        for id in ["", "C", "c1", "C1/x", "C\n"] {
            assert_eq!(
                links.put("T1", link("p1", id)),
                Err(SlackLinkRefusal::Invalid),
                "{id}"
            );
        }
        let mut twice = link("p1", "C1");
        twice.approvers.push(twice.approvers[0].clone());
        assert_eq!(links.put("T1", twice), Err(SlackLinkRefusal::Invalid));
        assert!(links.is_empty());
    }
}
