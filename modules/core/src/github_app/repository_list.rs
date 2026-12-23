//! The repositories an admin can choose from when adding a Project: what the
//! App and the stored tokens see on GitHub at that moment. Nothing is kept.
//! The server's own `gh` login is left out: it is a person's, and may see far
//! more than the server should offer.

use std::time::Duration;

use serde_json::{Value, json};
use termloop_providers::{GitHubAppConnection, GitHubRepositorySource};

use super::setup::unknown_reason;
use super::stored_tokens::{TokenProjects, project_of};
use crate::CoreRuntime;

/// Everything one list asks GitHub.
const LIST_DEADLINE: Duration = Duration::from_secs(20);

pub struct GitHubRepositoryListPlan {
    app: Option<GitHubAppConnection>,
    projects: TokenProjects,
}

impl CoreRuntime {
    pub fn plan_github_repository_list(&self) -> GitHubRepositoryListPlan {
        GitHubRepositoryListPlan {
            app: self
                .github_client
                .as_ref()
                .map(|github| github.app().clone()),
            projects: self.token_projects(),
        }
    }
}

impl GitHubRepositoryListPlan {
    /// Blocking: asks GitHub, only reading, within [`LIST_DEADLINE`]. Never
    /// call under the core lock. Names private repositories: only for an
    /// admin.
    pub fn execute(self) -> Value {
        let Some(app) = self.app.filter(GitHubAppConnection::may_act) else {
            return json!({ "connected": false, "owners": [], "failures": [] });
        };
        let list = app.list_repositories(LIST_DEADLINE);
        let projects = self.projects.repositories();
        let mut owners: Vec<(String, Vec<Value>)> = Vec::new();
        for seen in &list.repositories {
            let owner = &seen.repository.owner;
            let mut row = json!({
                "repository": format!("{owner}/{}", seen.repository.name),
                "private": seen.private,
            });
            if let Some(project) = project_of(&projects, &seen.repository) {
                row["projectId"] = project.into();
            }
            match owners
                .iter_mut()
                .find(|(name, _)| name.eq_ignore_ascii_case(owner))
            {
                Some((_, rows)) => rows.push(row),
                None => owners.push((owner.clone(), vec![row])),
            }
        }
        let only_public = |owner: &str| {
            list.only_public_owners
                .iter()
                .any(|name| name.eq_ignore_ascii_case(owner))
        };
        // Also an owner of whom nothing at all was seen.
        for owner in &list.only_public_owners {
            if !owners
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(owner))
            {
                owners.push((owner.clone(), Vec::new()));
            }
        }
        let owners = owners
            .into_iter()
            .map(|(owner, repositories)| {
                let only_public = only_public(&owner);
                let mut row = json!({ "owner": owner, "repositories": repositories });
                if only_public {
                    row["onlyPublicRepositories"] = true.into();
                }
                row
            })
            .collect::<Vec<_>>();
        let failures = list
            .failures
            .into_iter()
            .map(|(source, failure)| {
                let (source, owner) = match source {
                    GitHubRepositorySource::App { owner } => ("app", owner),
                    GitHubRepositorySource::Token { owner } => ("token", owner),
                };
                let mut row = json!({ "source": source, "reason": unknown_reason(failure) });
                if let Some(owner) = owner {
                    row["owner"] = owner.into();
                }
                row
            })
            .collect::<Vec<_>>();
        let mut answer = json!({ "connected": true, "owners": owners, "failures": failures });
        if list.more {
            answer["more"] = true.into();
        }
        answer
    }
}

#[cfg(test)]
mod tests;
