//! Who the developer of a change is when somebody wants to write to them, and
//! where they can be reached.

use serde_json::Value;
use termloop_domain::{
    AgentWorkSource, CONTACT_NAME_MAX_CHARS, CONTACT_SERVICE_MAX_CHARS, DeveloperContact,
    DeveloperContactSource, IssueLinkProvider, PlaybookActionRecipient, PlaybookStepAction,
    ProjectDevelopers, SeenDeveloper, is_workflow_branch,
};

use super::pull_request_verdicts::link_pull_request;
use crate::{CoreError, CoreRuntime, store_error};

/// Pull requests opened for one that was itself opened for another.
const OPENED_FOR_MAX: usize = 5;

/// The developer of a change and the Task whose pull request they opened.
pub(crate) struct ChangeDeveloper {
    pub(crate) login: String,
    pub(crate) task_id: String,
}

/// Why nobody can be written to about a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoDeveloper {
    Unknown,
    Bot,
}

impl CoreRuntime {
    /// Whether the Project has to remember who opened its pull requests: it
    /// chooses among them, or its workflow writes to them.
    pub(super) fn remembers_developers(&self, project_id: &str) -> bool {
        self.store.only_enabled_developers(project_id)
            || self
                .store
                .playbook_for_project(project_id)
                .is_some_and(|playbook| {
                    playbook
                        .milestones
                        .iter()
                        .flat_map(|step| step.on_yes_actions.iter().chain(&step.on_no_actions))
                        .any(|action| {
                            matches!(action, PlaybookStepAction::Agent(action)
                                if action.recipient == Some(PlaybookActionRecipient::Developer))
                        })
                })
    }

    /// Whoever opened the pull request that carries a change. One a workflow
    /// or one of its agents opened leads back to the change it was opened for.
    pub(crate) fn developer_of_change(
        &self,
        task_id: &str,
    ) -> Result<ChangeDeveloper, NoDeveloper> {
        let mut task_id = task_id;
        for _ in 0..OPENED_FOR_MAX {
            let Some((work, run)) = self.opened_here(task_id) else {
                return Err(NoDeveloper::Unknown);
            };
            if let Some(run) = run {
                task_id = &run.task_id;
                continue;
            }
            return match work.map(|work| work.source) {
                // An agent opened it, and for whom is no longer known.
                Some(
                    AgentWorkSource::Dashboard
                    | AgentWorkSource::Cli
                    | AgentWorkSource::Workflow
                    | AgentWorkSource::Request,
                ) => Err(NoDeveloper::Unknown),
                None => self.opener_of(task_id),
            };
        }
        Err(NoDeveloper::Unknown)
    }

    fn opener_of(&self, task_id: &str) -> Result<ChangeDeveloper, NoDeveloper> {
        let project_id = &self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .ok_or(NoDeveloper::Unknown)?
            .project_id;
        let record = self.store.project_developers(project_id);
        let recorded = record.and_then(|record| {
            let login = record.change(task_id)?.login.as_deref()?;
            Some((
                login,
                record.developer(login).is_some_and(|known| known.bot),
            ))
        });
        let link = self.store.issue_links().iter().find(|link| {
            link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest
        });
        let facts = link.and_then(|link| {
            let (repository, number) = link_pull_request(link)?;
            self.pull_request_facts(link, &repository, number)
        });
        if facts.is_some_and(|facts| is_workflow_branch(&facts.head.name)) {
            return Err(NoDeveloper::Unknown);
        }
        let (login, bot) = recorded
            .or_else(|| {
                let opener = facts?.opened_by.as_ref()?;
                Some((opener.login.as_str(), opener.bot))
            })
            .ok_or(NoDeveloper::Unknown)?;
        if bot || login.ends_with("[bot]") {
            return Err(NoDeveloper::Bot);
        }
        Ok(ChangeDeveloper {
            login: login.to_owned(),
            task_id: task_id.to_owned(),
        })
    }

    pub(crate) fn developer_contacts(
        &self,
        project_id: &str,
        login: &str,
    ) -> Vec<DeveloperContact> {
        self.store
            .project_developers(project_id)
            .and_then(|record| record.developer(login))
            .map(|developer| developer.contacts.clone())
            .unwrap_or_default()
    }

    /// Keeps whom an agent found and wrote to for a developer's change, for
    /// the next message.
    pub(crate) fn keep_found_contact(
        &mut self,
        project_id: &str,
        developer: &ChangeDeveloper,
        contact: DeveloperContact,
    ) {
        let mut record = self
            .store
            .project_developers(project_id)
            .cloned()
            .unwrap_or_else(|| ProjectDevelopers::new(project_id));
        if record.developer(&developer.login).is_none() {
            let task_is_known = self
                .store
                .tasks()
                .iter()
                .any(|task| task.id == developer.task_id && task.project_id == project_id);
            if !task_is_known {
                return;
            }
            record.record_change(
                &developer.task_id,
                Some(SeenDeveloper {
                    login: developer.login.clone(),
                    bot: false,
                    pull_request_at_epoch_ms: None,
                }),
            );
        }
        record.keep_found_contact(&developer.login, contact);
        // Without it the next agent looks the person up again.
        let _ = self
            .store
            .record_project_developers(&self.write_authority, record);
    }

    /// `developer.contactSet`: an admin says who a developer is in a service,
    /// or, without a name, has what is known forgotten.
    pub(crate) fn set_developer_contact(&mut self, params: Value) -> Result<Value, CoreError> {
        let text = |name: &str| {
            params
                .get(name)
                .and_then(Value::as_str)
                .map(str::trim)
                .ok_or_else(|| CoreError::InvalidParams(name.into()))
        };
        let (project_id, login, service) = (text("projectId")?, text("login")?, text("service")?);
        if !self.project_exists(project_id) {
            return Err(CoreError::NotFound);
        }
        let contact = params
            .get("name")
            .is_some()
            .then(|| {
                DeveloperContact::new(
                    service,
                    text("name")?,
                    DeveloperContactSource::Admin,
                    None,
                )
                .ok_or_else(|| {
                    CoreError::InvalidParams(format!(
                        "name: a contact is a service of at most {CONTACT_SERVICE_MAX_CHARS} characters and a name of at most {CONTACT_NAME_MAX_CHARS}, each on one line and without a mail address"
                    ))
                })
            })
            .transpose()?;
        let mut record = self
            .store
            .project_developers(project_id)
            .cloned()
            .ok_or(CoreError::DeveloperUnknown)?;
        if !record
            .set_contact(login, service, contact)
            .ok_or(CoreError::DeveloperUnknown)?
        {
            return Err(CoreError::InvalidParams(
                "service: this developer has as many contacts as can be kept".into(),
            ));
        }
        self.store
            .record_project_developers(&self.write_authority, record)
            .map_err(store_error)?;
        Ok(self.developers_json(project_id))
    }
}
