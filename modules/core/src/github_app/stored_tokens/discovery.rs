//! Adding a token without naming a repository: GitHub says which ones it
//! sees. When they belong to several owners, an admin chooses for which of
//! them it is stored; until then it waits in memory only.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use termloop_platform::MonotonicDeadline;
use termloop_providers::{
    GitHubDiscoveredRepository, GitHubDiscoveredToken, GitHubPermissionState, GitHubRepository,
};
use uuid::Uuid;

use super::{
    CHECK_DEADLINE, GitHubTokenRefusal, TokenParts, TokenProjects, owner_param, refuse, same_owner,
    token_param,
};
use crate::{CoreError, CoreRuntime, required_string};

/// Reading the list leaves this much of [`CHECK_DEADLINE`] for checking the
/// permissions.
const LISTING_DEADLINE: Duration = Duration::from_secs(18);
const CHOICE_LIFETIME: Duration = Duration::from_secs(5 * 60);
const CHOICES_MAX: usize = 4;
const CHOSEN_OWNERS_MAX: usize = 100;

struct PendingChoice {
    id: String,
    until: MonotonicDeadline,
    found: GitHubDiscoveredToken,
}

/// Tokens waiting for an admin to choose their owners, in memory only. One
/// leaves, and its secret is wiped, when it is chosen or cancelled, when its
/// time is over, or when newer ones need its place.
#[derive(Clone)]
pub struct PendingTokenChoices {
    waiting: Arc<Mutex<Vec<PendingChoice>>>,
    lifetime: Duration,
}

impl Default for PendingTokenChoices {
    fn default() -> Self {
        Self {
            waiting: Arc::default(),
            lifetime: CHOICE_LIFETIME,
        }
    }
}

impl PendingTokenChoices {
    #[cfg(test)]
    pub(super) fn with_lifetime(lifetime: Duration) -> Self {
        Self {
            lifetime,
            ..Self::default()
        }
    }

    /// The waiting ones, without any whose time is over.
    fn current(&self) -> MutexGuard<'_, Vec<PendingChoice>> {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.retain(|choice| choice.until.remaining().is_some());
        waiting
    }

    /// Wipes every token whose time is over. Whoever made one wait calls it
    /// again after [`Self::lifetime`].
    pub fn drop_expired(&self) {
        drop(self.current());
    }

    pub fn lifetime(&self) -> Duration {
        self.lifetime
    }

    #[cfg(test)]
    pub(super) fn held(&self) -> usize {
        self.waiting.lock().unwrap().len()
    }

    fn hold(&self, found: GitHubDiscoveredToken) -> Result<String, GitHubTokenRefusal> {
        let until =
            MonotonicDeadline::after(self.lifetime).map_err(|_| GitHubTokenRefusal::Unavailable)?;
        let id = Uuid::new_v4().to_string();
        let mut waiting = self.current();
        if waiting.len() >= CHOICES_MAX {
            waiting.remove(0);
        }
        waiting.push(PendingChoice {
            id: id.clone(),
            until,
            found,
        });
        Ok(id)
    }

    fn take(&self, id: &str) -> Option<GitHubDiscoveredToken> {
        let mut waiting = self.current();
        let index = waiting.iter().position(|choice| choice.id == id)?;
        Some(waiting.remove(index).found)
    }
}

pub struct GitHubTokenDiscovery {
    parts: TokenParts,
    projects: TokenProjects,
    choices: PendingTokenChoices,
    owner: Option<String>,
    token: zeroize::Zeroizing<Vec<u8>>,
}

pub struct GitHubTokenChoice {
    parts: TokenParts,
    projects: TokenProjects,
    choices: PendingTokenChoices,
    id: String,
    owners: Vec<String>,
}

pub struct GitHubTokenChoiceCancellation {
    choices: PendingTokenChoices,
    id: String,
}

impl CoreRuntime {
    pub fn github_token_choices(&self) -> PendingTokenChoices {
        self.github_app.token_choices.clone()
    }

    /// `params` is consumed: the token in it is wiped with the plan.
    pub fn plan_github_token_discovery(
        &self,
        mut params: Value,
    ) -> Result<GitHubTokenDiscovery, CoreError> {
        let token = token_param(&mut params)?;
        let owner = match params.get("owner") {
            None | Some(Value::Null) => None,
            Some(_) => Some(owner_param(&params)?),
        };
        Ok(GitHubTokenDiscovery {
            parts: self.github_token_parts()?,
            projects: self.token_projects(),
            choices: self.github_token_choices(),
            owner,
            token,
        })
    }

    pub fn plan_github_token_choice(&self, params: &Value) -> Result<GitHubTokenChoice, CoreError> {
        let owners = params
            .get("owners")
            .and_then(Value::as_array)
            .filter(|owners| (1..=CHOSEN_OWNERS_MAX).contains(&owners.len()))
            .and_then(|owners| {
                owners
                    .iter()
                    .map(|owner| owner.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(|| CoreError::InvalidParams("owners".into()))?;
        Ok(GitHubTokenChoice {
            parts: self.github_token_parts()?,
            projects: self.token_projects(),
            choices: self.github_token_choices(),
            id: required_string(params, "id")?,
            owners,
        })
    }

    pub fn plan_github_token_choice_cancellation(
        &self,
        params: &Value,
    ) -> Result<GitHubTokenChoiceCancellation, CoreError> {
        Ok(GitHubTokenChoiceCancellation {
            choices: self.github_token_choices(),
            id: required_string(params, "id")?,
        })
    }
}

impl GitHubTokenDiscovery {
    /// Blocking: asks GitHub, only reading, and writes the private document
    /// when there is nothing to choose. Never call under the core lock.
    pub fn execute(mut self) -> Result<Value, CoreError> {
        if self.parts.app.stored_tokens_unreadable() {
            return Err(refuse(GitHubTokenRefusal::StoredUnreadable));
        }
        let deadline = check_deadline()?;
        let found = self
            .parts
            .app
            .discover_token(std::mem::take(&mut *self.token), LISTING_DEADLINE)
            .map_err(|failure| refuse(failure.into()))?;
        let projects = self.projects.repositories();
        let owners = by_owner(&found);
        if let Some(owner) = &self.owner {
            let seen = owners
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(owner))
                .map(|(name, _)| name.clone());
            // A list that was cut does not say that the owner is missing.
            let owner = match seen {
                Some(owner) => owner,
                None if found.more() => owner.clone(),
                None => return Err(refuse(GitHubTokenRefusal::OwnerNotVisible)),
            };
            return self.parts.store_for(&found, &[owner], &projects, deadline);
        }
        match owners.as_slice() {
            [] => Err(refuse(GitHubTokenRefusal::NoRepositoryVisible)),
            [(owner, _)] => {
                self.parts
                    .store_for(&found, std::slice::from_ref(owner), &projects, deadline)
            }
            _ => {
                let mut listing = listing_json(&found, |_| true, &projects);
                let id = self.choices.hold(found).map_err(refuse)?;
                listing["choice"] = json!({
                    "id": id,
                    "expiresInSeconds": self.choices.lifetime().as_secs(),
                });
                Ok(listing)
            }
        }
    }
}

impl GitHubTokenChoice {
    /// Blocking like [`GitHubTokenDiscovery::execute`]. The id is used up
    /// whatever comes of it.
    pub fn execute(self) -> Result<Value, CoreError> {
        let found = self
            .choices
            .take(&self.id)
            .ok_or(refuse(GitHubTokenRefusal::ChoiceGone))?;
        let mut chosen = Vec::new();
        for (owner, _) in by_owner(&found) {
            if self
                .owners
                .iter()
                .any(|named| named.eq_ignore_ascii_case(&owner))
            {
                chosen.push(owner);
            }
        }
        // Only owners that were offered.
        if chosen.len() != self.owners.len() {
            return Err(CoreError::InvalidParams("owners".into()));
        }
        self.parts.store_for(
            &found,
            &chosen,
            &self.projects.repositories(),
            check_deadline()?,
        )
    }
}

impl GitHubTokenChoiceCancellation {
    pub fn execute(self) -> Value {
        json!({ "removed": self.choices.take(&self.id).is_some() })
    }
}

impl TokenParts {
    /// Stores `found` for each of `owners`, checked against one repository of
    /// theirs while there is time, and answers with what it sees there.
    fn store_for(
        &self,
        found: &GitHubDiscoveredToken,
        owners: &[String],
        projects: &[(&str, GitHubRepository)],
        deadline: MonotonicDeadline,
    ) -> Result<Value, CoreError> {
        let mut tokens = Vec::with_capacity(owners.len());
        for owner in owners {
            let listed = found
                .repositories()
                .iter()
                .filter(|seen| seen.repository.owner.eq_ignore_ascii_case(owner))
                .collect::<Vec<_>>();
            // One of a list that was cut is asked for by a name known here.
            let telling = telling_repository(&listed, projects)
                .cloned()
                .or_else(|| self.known_repository(owner, projects));
            let remaining = deadline.remaining();
            let token = self
                .app
                .token_for_owner(
                    found,
                    owner,
                    telling.as_ref().filter(|_| remaining.is_some()),
                    remaining.unwrap_or_default(),
                )
                .map_err(|failure| refuse(failure.into()))?;
            // Neither listed nor answered for: nothing says it sees them.
            if listed.is_empty() && token.checked_repository().is_none() {
                return Err(refuse(GitHubTokenRefusal::OwnerNotVisible));
            }
            tokens.push(token);
        }
        self.keep(tokens, |_| true).map_err(refuse)?;
        let stored = |owner: &str| owners.iter().any(|name| name.eq_ignore_ascii_case(owner));
        let mut listing = listing_json(found, stored, projects);
        listing["tokens"] = owners.iter().map(|owner| self.token_json(owner)).collect();
        Ok(listing)
    }

    /// What the stored token of `owner` was checked against, or a Project's.
    fn known_repository(
        &self,
        owner: &str,
        projects: &[(&str, GitHubRepository)],
    ) -> Option<GitHubRepository> {
        self.app
            .stored_tokens()
            .iter()
            .find(|known| same_owner(known, owner))
            .and_then(|known| GitHubRepository::from_slug(known.checked_repository()?))
            .or_else(|| {
                projects
                    .iter()
                    .map(|(_, repository)| repository)
                    .find(|repository| repository.owner.eq_ignore_ascii_case(owner))
                    .cloned()
            })
    }
}

fn check_deadline() -> Result<MonotonicDeadline, CoreError> {
    MonotonicDeadline::after(CHECK_DEADLINE).map_err(|_| refuse(GitHubTokenRefusal::Unavailable))
}

/// The repository whose answers say the most about the token: a Project's,
/// else one that is not public and that the account may write to.
fn telling_repository<'a>(
    listed: &[&'a GitHubDiscoveredRepository],
    projects: &[(&str, GitHubRepository)],
) -> Option<&'a GitHubRepository> {
    listed
        .iter()
        .max_by_key(|seen| {
            (
                project_of(projects, &seen.repository).is_some(),
                seen.private,
                seen.write != GitHubPermissionState::Missing,
            )
        })
        .map(|seen| &seen.repository)
}

pub(in crate::github_app) fn project_of<'a>(
    projects: &[(&'a str, GitHubRepository)],
    repository: &GitHubRepository,
) -> Option<&'a str> {
    projects
        .iter()
        .find(|(_, known)| known.same_as(repository))
        .map(|(id, _)| *id)
}

type Owned<'a> = (String, Vec<&'a GitHubDiscoveredRepository>);

/// What the token sees by owner, in GitHub's order.
fn by_owner(found: &GitHubDiscoveredToken) -> Vec<Owned<'_>> {
    let mut owners: Vec<Owned<'_>> = Vec::new();
    for seen in found.repositories() {
        let owner = &seen.repository.owner;
        match owners
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case(owner))
        {
            Some((_, repositories)) => repositories.push(seen),
            None => owners.push((owner.clone(), vec![seen])),
        }
    }
    owners
}

/// Names what the token sees: only for the admin who gave it.
fn listing_json(
    found: &GitHubDiscoveredToken,
    shown: impl Fn(&str) -> bool,
    projects: &[(&str, GitHubRepository)],
) -> Value {
    let owners = by_owner(found)
        .into_iter()
        .filter(|(owner, _)| shown(owner))
        .map(|(owner, repositories)| {
            let repositories = repositories
                .into_iter()
                .map(|seen| {
                    let mut row = json!({
                        "repository": format!("{}/{}", seen.repository.owner, seen.repository.name),
                        "private": seen.private,
                        "write": seen.write,
                    });
                    if let Some(project) = project_of(projects, &seen.repository) {
                        row["projectId"] = project.into();
                    }
                    row
                })
                .collect::<Vec<_>>();
            json!({ "owner": owner, "repositories": repositories })
        })
        .collect::<Vec<_>>();
    let mut listing = json!({
        "accountLogin": found.login(),
        "kind": found.kind(),
        "owners": owners,
    });
    if found.more() {
        listing["more"] = true.into();
    }
    listing
}

#[cfg(test)]
mod tests;
