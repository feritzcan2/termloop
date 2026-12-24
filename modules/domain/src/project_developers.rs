//! Whose changes a Project works on, once it works for chosen people only.
//!
//! The developer of a change is the author of its first pull request. A
//! change that a person started by hand has none and is always on; one whose
//! author is not known is off.

use crate::{CONTACTS_PER_DEVELOPER_MAX, DeveloperContact, DeveloperContactSource};

/// Most developers one Project remembers. A Project with more forgets the one
/// that is off and was seen longest ago.
pub const DEVELOPERS_PER_PROJECT_MAX: usize = 500;
pub const DEVELOPER_LOGIN_MAX_BYTES: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectDeveloper {
    /// As GitHub spells it. Two logins that differ only in case are one.
    pub login: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bot: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enabled: bool,
    /// When they were last turned on or off; absent while nobody did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched_at_epoch_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pull_request_at_epoch_ms: Option<u64>,
    /// At most one for each service.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contacts: Vec<DeveloperContact>,
}

/// Whose change a Task is. Decided once, by its first pull request.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DeveloperChange {
    pub task_id: String,
    /// Absent for a change a person started by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectDevelopers {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub developers: Vec<ProjectDeveloper>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<DeveloperChange>,
    /// Since when the Project works for everybody again, after it had worked
    /// for chosen people only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub everyone_on_since_epoch_ms: Option<u64>,
}

/// Who opened a pull request, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenDeveloper {
    pub login: String,
    pub bot: bool,
    pub pull_request_at_epoch_ms: Option<u64>,
}

impl ProjectDevelopers {
    pub fn new(project_id: impl Into<String>) -> Self {
        Self {
            project_id: project_id.into(),
            ..Self::default()
        }
    }

    pub fn developer(&self, login: &str) -> Option<&ProjectDeveloper> {
        self.developers
            .iter()
            .find(|developer| developer.login.eq_ignore_ascii_case(login))
    }

    pub fn change(&self, task_id: &str) -> Option<&DeveloperChange> {
        self.changes.iter().find(|change| change.task_id == task_id)
    }

    /// Since when TermLoop works on a change: `None` while it does not, `0`
    /// when it always did. What happened before that moment is not made up
    /// for.
    pub fn change_on_since(&self, chosen_only: bool, task_id: &str) -> Option<u64> {
        let change = self.change(task_id);
        if change.is_some_and(|change| change.login.is_none()) {
            return Some(0);
        }
        let on = change
            .and_then(|change| change.login.as_deref())
            .and_then(|login| self.developer(login))
            .filter(|developer| developer.enabled);
        match on {
            Some(developer) => Some(developer.switched_at_epoch_ms.unwrap_or(0)),
            None if chosen_only => None,
            None => Some(self.everyone_on_since_epoch_ms.unwrap_or(0)),
        }
    }

    /// Remembers whose change a Task is, unless that is known already. New
    /// people start off.
    pub fn record_change(&mut self, task_id: &str, by: Option<SeenDeveloper>) {
        if let Some(change) = self.change(task_id) {
            // A later pull request of somebody else changes nothing here.
            let owner = change.login.clone();
            if let (Some(owner), Some(by)) = (owner, by)
                && owner.eq_ignore_ascii_case(&by.login)
            {
                self.record_developer(by);
            }
            return;
        }
        let login = by.as_ref().map(|by| by.login.clone());
        if by.is_some_and(|by| !self.record_developer(by)) {
            return;
        }
        self.changes.push(DeveloperChange {
            task_id: task_id.to_owned(),
            login,
        });
    }

    /// Whether they are on the list now.
    fn record_developer(&mut self, seen: SeenDeveloper) -> bool {
        if !valid_login(&seen.login) {
            return false;
        }
        if let Some(known) = self
            .developers
            .iter_mut()
            .find(|known| known.login.eq_ignore_ascii_case(&seen.login))
        {
            known.login = seen.login;
            known.bot = seen.bot;
            known.last_pull_request_at_epoch_ms = known
                .last_pull_request_at_epoch_ms
                .max(seen.pull_request_at_epoch_ms);
            return true;
        }
        if self.developers.len() >= DEVELOPERS_PER_PROJECT_MAX {
            let oldest = self
                .developers
                .iter()
                .enumerate()
                .filter(|(_, developer)| !developer.enabled)
                .min_by_key(|(_, developer)| developer.last_pull_request_at_epoch_ms)
                .map(|(index, _)| index);
            let Some(oldest) = oldest else { return false };
            self.developers.remove(oldest);
        }
        self.developers.push(ProjectDeveloper {
            login: seen.login,
            bot: seen.bot,
            enabled: false,
            switched_at_epoch_ms: None,
            last_pull_request_at_epoch_ms: seen.pull_request_at_epoch_ms,
            contacts: Vec::new(),
        });
        true
    }

    /// Remembers whom an agent found for a developer. One an admin set stays
    /// as it is.
    pub fn keep_found_contact(&mut self, login: &str, contact: DeveloperContact) {
        let Some(developer) = self.developer_mut(login) else {
            return;
        };
        let known = developer
            .contacts
            .iter()
            .position(|known| known.is_for(&contact.service));
        match known {
            Some(index) if developer.contacts[index].source == DeveloperContactSource::Admin => {}
            Some(index) => developer.contacts[index] = contact,
            None => {
                if developer.contacts.len() >= CONTACTS_PER_DEVELOPER_MAX {
                    let Some(oldest) = developer
                        .contacts
                        .iter()
                        .position(|known| known.source == DeveloperContactSource::Found)
                    else {
                        return;
                    };
                    developer.contacts.remove(oldest);
                }
                developer.contacts.push(contact);
            }
        }
    }

    /// Replaces what is known of a developer in `service`, or forgets it.
    /// `None` when nobody has that login, `Some(false)` when there is no room.
    pub fn set_contact(
        &mut self,
        login: &str,
        service: &str,
        contact: Option<DeveloperContact>,
    ) -> Option<bool> {
        let contacts = &mut self.developer_mut(login)?.contacts;
        if contact.is_some()
            && contacts.len() >= CONTACTS_PER_DEVELOPER_MAX
            && !contacts.iter().any(|known| known.is_for(service))
        {
            return Some(false);
        }
        contacts.retain(|known| !known.is_for(service));
        contacts.extend(contact);
        Some(true)
    }

    fn developer_mut(&mut self, login: &str) -> Option<&mut ProjectDeveloper> {
        self.developers
            .iter_mut()
            .find(|developer| developer.login.eq_ignore_ascii_case(login))
    }

    /// Turns one person on or off. `None` when nobody has that login,
    /// otherwise whether that changed anything.
    pub fn set_enabled(&mut self, login: &str, enabled: bool, now: u64) -> Option<bool> {
        let developer = self.developer_mut(login)?;
        if developer.enabled == enabled {
            return Some(false);
        }
        developer.enabled = enabled;
        developer.switched_at_epoch_ms = Some(now);
        Some(true)
    }

    /// From now on the Project works for chosen people only, and nobody is
    /// chosen yet.
    pub fn turn_everyone_off(&mut self, now: u64) {
        self.everyone_on_since_epoch_ms = None;
        for developer in &mut self.developers {
            if std::mem::take(&mut developer.enabled) {
                developer.switched_at_epoch_ms = Some(now);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.developers.is_empty()
            && self.changes.is_empty()
            && self.everyone_on_since_epoch_ms.is_none()
    }

    pub fn is_valid(&self) -> bool {
        !self.project_id.is_empty()
            && !self.is_empty()
            && self.developers.len() <= DEVELOPERS_PER_PROJECT_MAX
            && self
                .developers
                .iter()
                .enumerate()
                .all(|(index, developer)| {
                    valid_login(&developer.login)
                        && contacts_are_valid(&developer.contacts)
                        && !self.developers[index + 1..]
                            .iter()
                            .any(|other| other.login.eq_ignore_ascii_case(&developer.login))
                })
            && {
                let mut tasks = std::collections::HashSet::new();
                self.changes.iter().all(|change| {
                    !change.task_id.is_empty()
                        && change.login.as_deref().is_none_or(valid_login)
                        && tasks.insert(&change.task_id)
                })
            }
    }
}

fn contacts_are_valid(contacts: &[DeveloperContact]) -> bool {
    contacts.len() <= CONTACTS_PER_DEVELOPER_MAX
        && contacts.iter().enumerate().all(|(index, contact)| {
            contact.is_valid()
                && !contacts[..index]
                    .iter()
                    .any(|other| other.is_for(&contact.service))
        })
}

pub(crate) fn valid_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= DEVELOPER_LOGIN_MAX_BYTES
        && !login
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(login: &str, at: u64) -> Option<SeenDeveloper> {
        Some(SeenDeveloper {
            login: login.into(),
            bot: false,
            pull_request_at_epoch_ms: Some(at),
        })
    }

    #[test]
    fn everyone_starts_off_and_a_change_follows_its_developer() {
        let mut project = ProjectDevelopers::new("payments");
        project.record_change("t1", seen("Dana", 5));
        assert_eq!(project.change_on_since(true, "t1"), None);
        assert_eq!(project.change_on_since(true, "unknown"), None);
        assert_eq!(project.set_enabled("dana", true, 9), Some(true));
        assert_eq!(project.set_enabled("DANA", true, 12), Some(false));
        assert_eq!(project.set_enabled("octo", true, 12), None);
        assert_eq!(project.change_on_since(true, "t1"), Some(9));
        assert!(project.is_valid());
    }

    #[test]
    fn the_first_pull_request_decides_and_case_does_not_matter() {
        let mut project = ProjectDevelopers::new("payments");
        project.record_change("t1", seen("dana", 5));
        project.record_change("t1", seen("octo", 6));
        assert!(project.developer("octo").is_none());
        project.record_change("t2", seen("Dana", 4));
        assert_eq!(project.developers.len(), 1);
        assert_eq!(project.developers[0].login, "Dana");
        assert_eq!(project.developers[0].last_pull_request_at_epoch_ms, Some(5));
        assert_eq!(project.change("t1").unwrap().login.as_deref(), Some("dana"));
    }

    #[test]
    fn work_started_by_hand_is_always_on() {
        let mut project = ProjectDevelopers::new("payments");
        project.record_change("t1", None);
        project.turn_everyone_off(3);
        assert_eq!(project.change_on_since(true, "t1"), Some(0));
        assert!(project.is_valid());
    }

    #[test]
    fn choosing_people_turns_everyone_off_and_the_end_of_it_is_remembered() {
        let mut project = ProjectDevelopers::new("payments");
        project.record_change("t1", seen("dana", 5));
        project.set_enabled("dana", true, 6);
        project.turn_everyone_off(7);
        assert_eq!(project.change_on_since(true, "t1"), None);
        project.everyone_on_since_epoch_ms = Some(20);
        assert_eq!(project.change_on_since(false, "t1"), Some(20));
        assert_eq!(project.change_on_since(false, "t2"), Some(20));
    }

    #[test]
    fn a_found_contact_is_kept_and_an_admins_wins() {
        use DeveloperContactSource::{Admin, Found};
        let contact =
            |service: &str, name, source| DeveloperContact::new(service, name, source, None);
        let mut project = ProjectDevelopers::new("payments");
        project.record_change("t1", seen("dana", 5));
        project.keep_found_contact("DANA", contact("Chat", "Dana K", Found).unwrap());
        project.keep_found_contact("dana", contact("chat", "Dana Kaya", Found).unwrap());
        project.keep_found_contact("octo", contact("Chat", "Octo", Found).unwrap());
        assert_eq!(project.developer("dana").unwrap().contacts.len(), 1);
        assert_eq!(project.developers[0].contacts[0].name, "Dana Kaya");
        assert_eq!(
            project.set_contact("dana", "Chat", contact("Chat", "Dana the First", Admin)),
            Some(true)
        );
        project.keep_found_contact("dana", contact("Chat", "Somebody", Found).unwrap());
        assert_eq!(project.developers[0].contacts[0].name, "Dana the First");
        for index in 1..CONTACTS_PER_DEVELOPER_MAX {
            let service = format!("Chat {index}");
            project.set_contact("dana", &service, contact(&service, "Dana", Admin));
        }
        assert_eq!(
            project.set_contact("dana", "One more", contact("One more", "Dana", Admin)),
            Some(false)
        );
        project.keep_found_contact("dana", contact("One more", "Dana", Found).unwrap());
        assert_eq!(
            project.developers[0].contacts.len(),
            CONTACTS_PER_DEVELOPER_MAX
        );
        assert!(project.is_valid());
        assert_eq!(project.set_contact("dana", "chat", None), Some(true));
        assert_eq!(project.developers[0].contacts.len(), 4);
        assert_eq!(project.set_contact("octo", "Chat", None), None);
    }

    #[test]
    fn the_list_is_bounded_and_never_forgets_somebody_who_is_on() {
        let mut project = ProjectDevelopers::new("payments");
        project.record_change("t0", seen("dana", 0));
        project.set_enabled("dana", true, 1);
        for index in 1..=DEVELOPERS_PER_PROJECT_MAX as u64 {
            project.record_change(&format!("t{index}"), seen(&format!("d{index}"), index));
        }
        assert_eq!(project.developers.len(), DEVELOPERS_PER_PROJECT_MAX);
        assert!(project.developer("dana").is_some());
        assert!(project.developer("d1").is_none());
        assert!(project.is_valid());
    }
}
