//! An action that writes to the developer of the change.
//!
//! Nobody is named in the workflow: the recipient is whoever opened the pull
//! request, looked up again for each run. When no contact is known, GitHub is
//! asked first how they sign their commits. That answer stays in memory until
//! the agent starts, goes into its prompt, and nowhere else.

use std::time::Duration;

use serde::Deserialize;
use termloop_domain::{
    CONTACT_NAME_MAX_CHARS, DeveloperContact, DeveloperContactSource, PlaybookActionRecipient,
    PlaybookActionRun, PlaybookActionSentTo, PlaybookActionState, PlaybookStepAction,
    is_github_service, message_services, outside_action_message, same_service, without_addresses,
};
use termloop_invocation::{CommitAuthorFacts, MessageRecipient};
use termloop_providers::{CommitAuthor, GitHubClient, GitHubRepository};

use super::Ready;
use crate::task_source::developer_contacts::{ChangeDeveloper, NoDeveloper};
use crate::task_source::link_pull_request;
use crate::{CoreError, CoreRuntime};

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(20);

/// What is known of how one run's developer signs commits.
pub(super) enum AuthorLookup {
    Wanted(ChangeDeveloper),
    Asked,
    Known(Option<CommitAuthor>),
}

/// Whom one run writes to, for its report.
pub(super) struct RunMessage {
    developer: ChangeDeveloper,
    services: Vec<String>,
}

/// One question to GitHub, planned under the core lock.
pub struct CommitAuthorLookup {
    run_id: String,
    repository: GitHubRepository,
    number: u64,
    login: String,
    github: Option<GitHubClient>,
}

impl CommitAuthorLookup {
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Blocking: asks GitHub. Never call it under the core lock. Without an
    /// answer the agent has the login alone to go by.
    pub fn execute(&self) -> Option<CommitAuthor> {
        self.github
            .as_ref()?
            .pull_request_commit_author(&self.repository, self.number, &self.login, LOOKUP_TIMEOUT)
            .ok()
            .flatten()
    }
}

pub(super) enum NotYet {
    /// GitHub is asked first.
    LooksUp,
    /// Nobody can be written to; the sentence says why.
    Never(&'static str),
}

/// What an agent says about a message it sent, as the JSON its prompt asks
/// for.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SentMessage {
    service: String,
    name: String,
    #[serde(default)]
    id: Option<String>,
    text: String,
}

const SENT_FORM: &str = "message: after done it has to be one JSON object with service, one of the listed ones, name, the person's name there without a mail address, id if known, and text, one short sentence";

impl CoreRuntime {
    /// The run with its recipient, when its action is a message to the
    /// developer.
    pub(super) fn with_recipient(
        &mut self,
        run: &PlaybookActionRun,
        mut ready: Ready,
    ) -> Result<Ready, NotYet> {
        if let Some((recipient, message)) =
            self.message_recipient(run, &ready.context.tools, ready.repository.is_some())?
        {
            ready.context.recipient = Some(recipient);
            ready.message = Some(message);
        }
        Ok(ready)
    }

    pub(super) fn message_recipient(
        &mut self,
        run: &PlaybookActionRun,
        tools: &[String],
        repository: bool,
    ) -> Result<Option<(MessageRecipient, RunMessage)>, NotYet> {
        let to_developer = self.action_subject(run).is_ok_and(|subject| {
            matches!(subject.action, PlaybookStepAction::Agent(action)
                if action.recipient == Some(PlaybookActionRecipient::Developer))
        });
        if !to_developer {
            return Ok(None);
        }
        let developer = self.developer_of_change(&run.task_id).map_err(|problem| {
            NotYet::Never(match problem {
                NoDeveloper::Unknown => {
                    "It is not known who opened this pull request, so nobody was written to."
                }
                NoDeveloper::Bot => "A bot opened this pull request, so nobody was written to.",
            })
        })?;
        let services = message_services(tools, repository);
        let mut contacts = self.developer_contacts(&run.project_id, &developer.login);
        contacts.retain(|contact| services.iter().any(|service| contact.is_for(service)));
        let known = !contacts.is_empty() || services.iter().all(|name| is_github_service(name));
        let commit_author = if known {
            None
        } else {
            match self.outside_actions.authors.get(&run.id) {
                Some(AuthorLookup::Known(author)) => author.clone(),
                Some(_) => return Err(NotYet::LooksUp),
                None => {
                    self.outside_actions
                        .authors
                        .insert(run.id.clone(), AuthorLookup::Wanted(developer));
                    return Err(NotYet::LooksUp);
                }
            }
        };
        Ok(Some((
            MessageRecipient {
                login: developer.login.clone(),
                services: services.clone(),
                contacts,
                commit_author: commit_author.map(|author| CommitAuthorFacts {
                    name: author.name,
                    address: author.address,
                }),
            },
            RunMessage {
                developer,
                services,
            },
        )))
    }

    /// The questions waiting runs have for GitHub, each once.
    pub fn take_commit_author_lookups(&mut self) -> Vec<CommitAuthorLookup> {
        let wanted = self
            .outside_actions
            .authors
            .iter_mut()
            .filter(|(_, lookup)| matches!(lookup, AuthorLookup::Wanted(_)))
            .filter_map(
                |(run_id, lookup)| match std::mem::replace(lookup, AuthorLookup::Asked) {
                    AuthorLookup::Wanted(developer) => Some((run_id.clone(), developer)),
                    _ => None,
                },
            )
            .collect::<Vec<_>>();
        let mut lookups = Vec::new();
        for (run_id, developer) in wanted {
            let target = self
                .store
                .issue_links()
                .iter()
                .filter(|link| link.task_id == developer.task_id)
                .find_map(link_pull_request);
            match target {
                Some((repository, number)) => lookups.push(CommitAuthorLookup {
                    run_id,
                    repository,
                    number,
                    login: developer.login,
                    github: self.github_client.clone(),
                }),
                None => self.note_commit_author(&run_id, None),
            }
        }
        lookups
    }

    /// The run may start now, with or without an answer.
    pub fn note_commit_author(&mut self, run_id: &str, author: Option<CommitAuthor>) {
        if let Some(lookup) = self.outside_actions.authors.get_mut(run_id) {
            *lookup = AuthorLookup::Known(author);
        }
    }

    /// Nothing about a person stays for a run that no longer waits.
    pub(super) fn forget_commit_authors(&mut self) {
        let runs = self.store.playbook_action_runs();
        self.outside_actions.authors.retain(|run_id, _| {
            runs.iter()
                .any(|run| run.id == *run_id && run.state == PlaybookActionState::Waiting)
        });
    }

    /// Keeps the person a run found.
    pub(super) fn keep_message_contact(
        &mut self,
        run_id: &str,
        message: &RunMessage,
        contact: DeveloperContact,
    ) {
        if is_github_service(&contact.service) {
            return;
        }
        let project_id = self
            .store
            .playbook_action_runs()
            .iter()
            .find(|run| run.id == run_id)
            .map(|run| run.project_id.clone());
        if let Some(project_id) = project_id {
            self.keep_found_contact(&project_id, &message.developer, contact);
        }
    }
}

impl RunMessage {
    /// What is kept of the report of a message that was sent.
    pub(super) fn sent(
        &self,
        report: &str,
    ) -> Result<(String, PlaybookActionSentTo, DeveloperContact), CoreError> {
        let refused = || CoreError::InvalidParams(SENT_FORM.into());
        let sent = serde_json::from_str::<SentMessage>(report.trim()).map_err(|_| refused())?;
        let service = self
            .services
            .iter()
            .find(|service| same_service(service, &sent.service))
            .ok_or_else(refused)?;
        let name = if is_github_service(service) {
            self.developer.login.clone()
        } else {
            sent.name.chars().take(CONTACT_NAME_MAX_CHARS).collect()
        };
        let contact = DeveloperContact::new(
            service,
            &name,
            DeveloperContactSource::Found,
            sent.id.as_deref(),
        )
        .ok_or_else(refused)?;
        let text = self.sentence(&sent.text).ok_or_else(refused)?;
        let sent_to = PlaybookActionSentTo {
            login: self.developer.login.clone(),
            name: contact.name.clone(),
            service: contact.service.clone(),
        };
        Ok((text, sent_to, contact))
    }

    /// An agent's sentence as it is shown: never with an address in it.
    pub(super) fn sentence(&self, text: &str) -> Option<String> {
        outside_action_message(&without_addresses(&outside_action_message(text)?))
    }
}
