//! Which Slack channels ask for work in which Project, and who may approve
//! there. Holds no secret: the keys are never part of durable state.

pub const SLACK_CHANNELS_PER_PROJECT_MAX: usize = 5;
pub const SLACK_LINKS_MAX: usize = 1_000;
pub const SLACK_APPROVERS_MAX: usize = 20;
pub const SLACK_NAME_MAX_CHARS: usize = 80;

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

    /// Adds a link, or changes the one that channel has with the same
    /// Project. Links of another workspace are dropped.
    pub fn put(&mut self, workspace_id: &str, mut link: SlackLink) -> Result<(), SlackLinkRefusal> {
        let mut next = Self {
            workspace_id: workspace_id.to_owned(),
            links: self.of_workspace(workspace_id).to_vec(),
        };
        match next
            .links
            .iter_mut()
            .find(|known| known.channel_id == link.channel_id)
        {
            Some(known) if known.project_id != link.project_id => {
                return Err(SlackLinkRefusal::ChannelTaken);
            }
            Some(known) => {
                link.linked_at_epoch_ms = known.linked_at_epoch_ms;
                *known = link;
            }
            None => {
                let of_project = next
                    .links
                    .iter()
                    .filter(|known| known.project_id == link.project_id)
                    .count();
                if of_project >= SLACK_CHANNELS_PER_PROJECT_MAX
                    || next.links.len() >= SLACK_LINKS_MAX
                {
                    return Err(SlackLinkRefusal::TooManyChannels);
                }
                next.links.push(link);
            }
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
            && self.approvers.len() <= SLACK_APPROVERS_MAX
            && self.approvers.iter().all(|person| {
                valid_slack_id(&person.id) && valid_name(&person.name) && people.insert(&person.id)
            })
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
        links.put("T1", changed).unwrap();
        assert_eq!(links.links.len(), SLACK_CHANNELS_PER_PROJECT_MAX);
        assert_eq!(links.links[0].linked_at_epoch_ms, 5);
        assert!(!links.links[0].may_approve("U1") && links.links[1].may_approve("U1"));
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
