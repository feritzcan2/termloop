//! What a Project that waits for the password of a package registry shows,
//! and how it goes on once an admin gave it. Agents work meanwhile in the
//! environment there is, be it the general one.

use serde_json::{Value, json};
use termloop_domain::{EnvironmentAttempt, EnvironmentSetupFailure as Failure};
use termloop_providers::package_registry::RegistryHost;

use super::registries::NamedRegistries;
use crate::package_registries::RegistryNeed;
use crate::{CoreError, CoreRuntime};

const WAIT: &str = "registryPassword";

/// The reason in words that follow "because".
pub(super) fn reason(attempt: &EnvironmentAttempt) -> String {
    let host = attempt.detail.as_deref().unwrap_or("a package registry");
    if attempt.failure == Failure::RegistryPasswordRejected {
        format!("{host} does not accept the password the server has for it")
    } else {
        format!("the server needs a password for {host}")
    }
}

impl RegistryNeed {
    pub(super) fn failure(&self) -> Failure {
        if self.is_rejected {
            Failure::RegistryPasswordRejected
        } else {
            Failure::RegistryPasswordNeeded
        }
    }
}

impl CoreRuntime {
    pub(super) fn note_named_registries(&self, project_id: &str, named: Option<NamedRegistries>) {
        if let Some(named) = named {
            self.package_registries.note_named(project_id, named);
        }
    }

    /// The registry whose password this Project lacks.
    pub(crate) fn registry_need(&self, project_id: &str) -> Option<RegistryNeed> {
        let automation = self.automation_of(project_id);
        let of_setup = (!automation.settled && automation.fingerprint.is_some())
            .then(|| {
                automation
                    .attempts
                    .iter()
                    .rev()
                    .find(|attempt| attempt.failure.is_of_a_registry())
            })
            .flatten()
            .and_then(|attempt| {
                let host = RegistryHost::parse(attempt.detail.as_deref()?)?;
                Some(RegistryNeed {
                    kind: self.package_registries.kind_of(project_id, &host),
                    host,
                    is_rejected: attempt.failure == Failure::RegistryPasswordRejected,
                })
            });
        of_setup.or_else(|| self.package_registries.need_of(project_id))
    }

    /// Adds it to what people see of the Project's environment.
    pub(super) fn add_registry_wait(&self, project_id: &str, status: &mut Value) {
        let Some(need) = self.registry_need(project_id) else {
            return;
        };
        let mut registry = json!({
            "host": need.host,
            "reason": if need.is_rejected { "rejected" } else { "missing" },
        });
        if let Some(kind) = need.kind {
            registry["kind"] = json!(kind);
        }
        status["registry"] = registry;
        if status.get("waitingFor").is_none() {
            status["waitingFor"] = json!(WAIT);
        }
        // Its environment stays in use; only its packages are not renewed.
        if matches!(status["state"].as_str(), Some("ready" | "manual"))
            && let Some(said) = status["explanation"].as_str()
            && !said.contains(need.host.name())
        {
            let why = if need.is_rejected {
                format!(
                    "{} no longer accepts the password the server has for it",
                    need.host
                )
            } else {
                format!("the server has no password for {}", need.host)
            };
            status["explanation"] = json!(format!(
                "{said} New packages cannot be fetched, because {why}."
            ));
        }
    }

    /// An admin gave the password for `host`: what it kept back is tried
    /// again at once.
    pub(crate) fn environments_go_on_with_registry(
        &mut self,
        host: &RegistryHost,
    ) -> Result<(), CoreError> {
        for project_id in self.projects_with_registry(host) {
            let mut automation = self.automation_of(&project_id);
            automation.dependencies = None;
            if !automation.settled {
                automation.fingerprint = None;
                automation.next = None;
                automation.begun = 0;
            }
            self.keep_automation(automation)?;
            self.look_later(&project_id, 0, None);
        }
        Ok(())
    }
}
