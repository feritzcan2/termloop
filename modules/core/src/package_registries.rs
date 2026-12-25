//! The passwords of private package registries: one for each host, for the
//! whole server, and used only for the Projects whose tracked branch names
//! that host.
//!
//! They are one private document in the daemon's state directory, apart from
//! the state document. No answer, error, or log ever holds one, and none
//! enters a container: see the relay of `termloop_providers`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
pub use termloop_providers::package_registry::RegistryClient;
use termloop_providers::package_registry::{
    RegistryAcceptance, RegistryCredential, RegistryCredentialMalformed, RegistryHost,
    RegistryKind, RelayedRegistry, RelayedUse, StoredRegistries, StoredRegistry,
    registries_from_private_document, registries_to_private_document,
};

use crate::runtime::playbook_evaluation::environment_setup::registries::{
    NamedRegistries, NamedRegistry,
};
use crate::runtime::playbook_evaluation::run_container::registry_relay::RegistryAccess;
use crate::{CoreError, CoreRuntime, required_string};

/// Under the state directory; its directory and file are private to the
/// daemon's OS user.
pub const PACKAGE_REGISTRIES_DIRECTORY: &str = "package-registries";
const FILE: &str = "passwords.json";
const DOCUMENT_MAX_BYTES: usize = 1024 * 1024;
const HOSTS_MAX: usize = 100;

/// The passwords could not be read or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the passwords of the package registries are not readable")]
pub struct RegistryStoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    HostMalformed,
    UserNameMalformed,
    PasswordMalformed,
    AlreadyGiven,
    NotGiven,
    TooMany,
    /// The registry itself does not take it.
    Rejected,
    StorageFailed,
    Unavailable,
}

impl Refusal {
    fn code(self) -> &'static str {
        match self {
            Self::HostMalformed => "hostMalformed",
            Self::UserNameMalformed => "userNameMalformed",
            Self::PasswordMalformed => "passwordMalformed",
            Self::AlreadyGiven => "alreadyGiven",
            Self::NotGiven => "notGiven",
            Self::TooMany => "tooMany",
            Self::Rejected => "rejected",
            Self::StorageFailed => "storageFailed",
            Self::Unavailable => "unavailable",
        }
    }
}

/// What a Project waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RegistryNeed {
    pub(crate) host: RegistryHost,
    pub(crate) kind: Option<RegistryKind>,
    /// There is a password, and the registry does not take it.
    pub(crate) is_rejected: bool,
}

impl RegistryNeed {
    fn missing(registry: &NamedRegistry) -> Self {
        Self {
            host: registry.host.clone(),
            kind: Some(registry.kind),
            is_rejected: false,
        }
    }
}

#[derive(Default)]
struct Live {
    file: Option<PathBuf>,
    stored: StoredRegistries,
    unreadable: bool,
    client: Option<RegistryClient>,
    /// What each Project's tracked branch named when it was last read.
    named: BTreeMap<String, NamedRegistries>,
    /// What a refresh of a Project's packages last failed for.
    needs: BTreeMap<String, RegistryNeed>,
}

/// The passwords, shared by the core and what fetches packages.
#[derive(Clone, Default)]
pub struct PackageRegistries {
    live: Arc<Mutex<Live>>,
    /// One change of the file at a time.
    changing: Arc<Mutex<()>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl PackageRegistries {
    /// Writes the document as `change` makes it, and only then uses it.
    /// Blocking.
    fn change(&self, change: impl FnOnce(&mut StoredRegistries)) -> Result<(), Refusal> {
        let _one = lock(&self.changing);
        let (file, mut stored) = {
            let live = lock(&self.live);
            let file = live.file.clone().ok_or(Refusal::Unavailable)?;
            (file, live.stored.clone())
        };
        change(&mut stored);
        let written = if stored.is_empty() {
            termloop_platform::remove_file_if_present(&file).map(|_| ())
        } else {
            let document = registries_to_private_document(&stored).ok_or(Refusal::StorageFailed)?;
            file.parent()
                .map_or(Ok(()), termloop_platform::ensure_private_directory)
                .and_then(|()| termloop_platform::atomic_replace_private_file(&file, &document))
        };
        written.map_err(|_| Refusal::StorageFailed)?;
        let mut live = lock(&self.live);
        live.stored = stored;
        live.unreadable = false;
        Ok(())
    }

    /// Takes what the tracked branch of a Project names now.
    pub(crate) fn note_named(&self, project_id: &str, named: NamedRegistries) {
        lock(&self.live).named.insert(project_id.to_owned(), named);
    }

    /// What fetching this Project's packages needs, when a password is there
    /// for a registry its tracked branch names.
    pub(crate) fn access_of(&self, project_id: &str) -> Option<Arc<RegistryAccess>> {
        let live = lock(&self.live);
        let named = live.named.get(project_id)?;
        let mut given = BTreeMap::new();
        let registries = named
            .registries
            .iter()
            .filter_map(|registry| {
                let stored = live.stored.get(&registry.host)?;
                given.insert(registry.host.clone(), stored.given_at_epoch_ms);
                Some(RelayedRegistry {
                    host: registry.host.clone(),
                    credential: stored.credential.clone(),
                    feeds: registry.feeds.iter().cloned().collect(),
                    files: registry.files.iter().cloned().collect(),
                })
            })
            .collect::<Vec<_>>();
        if registries.is_empty() {
            return None;
        }
        Some(Arc::new(RegistryAccess::new(
            registries,
            given,
            named.settings.clone(),
            live.client.clone()?,
        )))
    }

    /// Records how registries answered while packages were fetched, and names
    /// the one that is why it failed. `failed` is what the command printed.
    /// Blocking.
    pub(crate) fn settle(
        &self,
        project_id: &str,
        access: Option<&RegistryAccess>,
        failed: Option<&str>,
    ) -> Option<RegistryNeed> {
        let uses = access.map(RegistryAccess::uses).unwrap_or_default();
        let is_rejected = |used: &RelayedUse| used.rejected && (failed.is_some() || !used.accepted);
        let news = {
            let live = lock(&self.live);
            uses.iter()
                .filter_map(|(host, used)| {
                    let stored = live.stored.get(host)?;
                    // Another one may have been given meanwhile.
                    let is_same = access?.given_at(host) == Some(stored.given_at_epoch_ms);
                    let acceptance = match used {
                        used if is_rejected(used) => RegistryAcceptance::Rejected,
                        used if used.accepted => RegistryAcceptance::Accepted,
                        _ => return None,
                    };
                    (is_same && stored.acceptance != acceptance).then(|| (host.clone(), acceptance))
                })
                .collect::<Vec<_>>()
        };
        if !news.is_empty() {
            let now = termloop_platform::current_epoch_ms();
            let recorded = self.change(|stored| {
                for (host, acceptance) in news {
                    if let Some(registry) = stored.get_mut(&host) {
                        registry.acceptance = acceptance;
                        registry.since_epoch_ms = now;
                    }
                }
            });
            // The password itself is stored; only what is shown of it is old.
            let _ = recorded;
        }
        let named = lock(&self.live).named.get(project_id).cloned();
        let need = failed.and_then(|output| {
            let named = named.as_ref()?;
            if let Some((host, _)) = uses.iter().find(|(_, used)| is_rejected(used)) {
                return Some(RegistryNeed {
                    host: host.clone(),
                    kind: kind_of(named, host),
                    is_rejected: true,
                });
            }
            let has_none = |host: &RegistryHost| !uses.contains_key(host);
            named
                .refused_by(output, |registry| has_none(&registry.host))
                .or_else(|| {
                    named.certain().find(|registry| {
                        has_none(&registry.host)
                            && output.contains(registry.host.name())
                            && registry.host.is_on_private_address()
                    })
                })
                .map(RegistryNeed::missing)
        });
        let mut live = lock(&self.live);
        match &need {
            Some(need) => live.needs.insert(project_id.to_owned(), need.clone()),
            None => live.needs.remove(project_id),
        };
        need
    }

    /// The registry without a password that `output` of a step says refused.
    /// Only the download step has the relay, so elsewhere one whose password
    /// is there stays closed, and asking for it again would not help.
    pub(crate) fn refused_elsewhere(&self, project_id: &str, output: &str) -> Option<RegistryNeed> {
        let live = lock(&self.live);
        live.named
            .get(project_id)?
            .refused_by(output, |registry| !live.stored.contains_key(&registry.host))
            .map(RegistryNeed::missing)
    }

    /// What a setup agent says it needs. It read untrusted text, so an admin
    /// is asked only for a host that the tracked branch itself names. `Err`
    /// is for the agent.
    pub(crate) fn wanted_by_agent(
        &self,
        project_id: &str,
        host: &str,
    ) -> Result<RegistryNeed, &'static str> {
        let live = lock(&self.live);
        let named = live
            .named
            .get(project_id)
            .into_iter()
            .flat_map(|named| &named.registries)
            .find(|registry| registry.host.name() == host || registry.host.to_string() == host)
            .ok_or(
                "needs: no package configuration or lockfile of the repository names this host, so a password for it would not be used. Do without it.",
            )?;
        if live.stored.contains_key(&named.host) {
            return Err(
                "needs: the server has the password for it. Your container does not get in with it, and fetchCommands do: submit those.",
            );
        }
        Ok(RegistryNeed::missing(named))
    }

    /// The addresses to look at before an agent is asked: of registries that
    /// have no password yet.
    pub(crate) fn unopened(&self, project_id: &str) -> Vec<(RegistryNeed, String)> {
        let live = lock(&self.live);
        live.named
            .get(project_id)
            .into_iter()
            .flat_map(NamedRegistries::certain)
            .filter(|registry| !live.stored.contains_key(&registry.host))
            .filter_map(|registry| {
                let (_, path) = registry.feeds.first()?;
                let address = format!("https://{}{path}", registry.host);
                Some((RegistryNeed::missing(registry), address))
            })
            .collect()
    }

    /// The registry whose password keeps this Project's packages from being
    /// refreshed.
    pub(crate) fn need_of(&self, project_id: &str) -> Option<RegistryNeed> {
        let live = lock(&self.live);
        if let Some(need) = live.needs.get(project_id) {
            return Some(need.clone());
        }
        // Also after a restart.
        let named = live.named.get(project_id)?;
        named
            .registries
            .iter()
            .find(|registry| {
                live.stored
                    .get(&registry.host)
                    .is_some_and(|stored| stored.acceptance == RegistryAcceptance::Rejected)
            })
            .map(|registry| RegistryNeed {
                host: registry.host.clone(),
                kind: Some(registry.kind),
                is_rejected: true,
            })
    }

    pub(crate) fn kind_of(&self, project_id: &str, host: &RegistryHost) -> Option<RegistryKind> {
        kind_of(lock(&self.live).named.get(project_id)?, host)
    }
}

fn kind_of(named: &NamedRegistries, host: &RegistryHost) -> Option<RegistryKind> {
    named
        .registries
        .iter()
        .find(|registry| registry.host == *host)
        .map(|registry| registry.kind)
}

/// A password to try and to store, outside the core lock.
pub struct RegistryPasswordGive {
    registries: PackageRegistries,
    host: RegistryHost,
    credential: RegistryCredential,
    replaces: bool,
}

pub struct RegistryPasswordRemove {
    registries: PackageRegistries,
    host: RegistryHost,
}

/// How a change of the passwords ended.
pub struct RegistryPasswordChange(Result<RegistryHost, &'static str>);

impl RegistryPasswordChange {
    /// Nobody knows how it ended; the list says what is stored.
    pub fn lost() -> Self {
        Self(Err(Refusal::Unavailable.code()))
    }
}

impl RegistryPasswordGive {
    /// Asks the registry first where that tells something. Nothing is stored
    /// when it refuses.
    pub async fn execute(self) -> RegistryPasswordChange {
        RegistryPasswordChange(self.give().await.map_err(Refusal::code))
    }

    async fn give(self) -> Result<RegistryHost, Refusal> {
        let Self {
            registries,
            host,
            credential,
            replaces,
        } = self;
        let (client, tried) = {
            let live = lock(&registries.live);
            if live.stored.contains_key(&host) != replaces {
                return Err(if replaces {
                    Refusal::NotGiven
                } else {
                    Refusal::AlreadyGiven
                });
            }
            if !replaces && live.stored.len() >= HOSTS_MAX {
                return Err(Refusal::TooMany);
            }
            let tried = live
                .named
                .values()
                .flat_map(|named| &named.registries)
                .filter(|registry| registry.host == host)
                .flat_map(|registry| &registry.feeds)
                .find_map(|(kind, path)| Some((*kind, tried_path(*kind, path)?)));
            (live.client.clone(), tried)
        };
        let accepted = match (client, tried) {
            (Some(client), Some((kind, path))) => {
                client.accepts(&host, kind, &path, &credential).await
            }
            _ => None,
        };
        if accepted == Some(false) {
            return Err(Refusal::Rejected);
        }
        let now = termloop_platform::current_epoch_ms();
        let given = StoredRegistry {
            credential,
            acceptance: match accepted {
                Some(_) => RegistryAcceptance::Accepted,
                None => RegistryAcceptance::Unchecked,
            },
            since_epoch_ms: now,
            given_at_epoch_ms: now,
        };
        let changed = host.clone();
        tokio::task::spawn_blocking(move || {
            registries.change(|stored| {
                stored.insert(changed.clone(), given);
            })?;
            lock(&registries.live)
                .needs
                .retain(|_, need| need.host != changed);
            Ok(())
        })
        .await
        .map_err(|_| Refusal::StorageFailed)??;
        Ok(host)
    }
}

/// What a registry of this kind shows nobody without a password, when it
/// wants one at all. Others answer their root to everybody, or to nobody.
fn tried_path(kind: RegistryKind, path: &str) -> Option<String> {
    let below = |file: &str| format!("{}/{file}", path.trim_end_matches('/'));
    match kind {
        RegistryKind::Nuget if path.ends_with(".json") => Some(path.to_owned()),
        RegistryKind::Pip => Some(below("")),
        RegistryKind::Cargo => Some(below("config.json")),
        RegistryKind::Composer if path.ends_with(".json") => Some(path.to_owned()),
        RegistryKind::Composer => Some(below("packages.json")),
        _ => None,
    }
}

impl RegistryPasswordRemove {
    pub async fn execute(self) -> RegistryPasswordChange {
        let Self { registries, host } = self;
        let removed = tokio::task::spawn_blocking(move || {
            // An unreadable document goes as a whole.
            let is_there = {
                let live = lock(&registries.live);
                live.unreadable || live.stored.contains_key(&host)
            };
            if !is_there {
                return Err(Refusal::NotGiven);
            }
            registries.change(|stored| {
                stored.remove(&host);
            })?;
            Ok(host)
        })
        .await
        .unwrap_or(Err(Refusal::StorageFailed));
        RegistryPasswordChange(removed.map_err(Refusal::code))
    }
}

impl CoreRuntime {
    /// Uses the passwords stored under `state_directory`, if any. `Err` when
    /// they are stored but unreadable: private registries then stay closed
    /// until the passwords are given again.
    pub fn configure_package_registries(
        &mut self,
        state_directory: &Path,
        client: Option<RegistryClient>,
    ) -> Result<(), RegistryStoreError> {
        let file = state_directory
            .join(PACKAGE_REGISTRIES_DIRECTORY)
            .join(FILE);
        let loaded = termloop_platform::read_bounded_file_if_present(&file, DOCUMENT_MAX_BYTES)
            .map(|bytes| bytes.map(zeroize::Zeroizing::new))
            .map_err(|_| RegistryStoreError)
            .and_then(|bytes| match bytes {
                None => Ok(StoredRegistries::new()),
                Some(bytes) => registries_from_private_document(&bytes).ok_or(RegistryStoreError),
            });
        *lock(&self.package_registries.live) = Live {
            file: Some(file),
            unreadable: loaded.is_err(),
            stored: loaded.as_ref().cloned().unwrap_or_default(),
            client,
            ..Live::default()
        };
        loaded.map(|_| ())
    }

    /// `packageRegistry.give` and, when `replaces`, `packageRegistry.replace`.
    /// `params` is consumed: the password in it is wiped with the plan.
    pub fn plan_registry_password(
        &self,
        mut params: Value,
        replaces: bool,
    ) -> Result<Result<RegistryPasswordGive, RegistryPasswordChange>, CoreError> {
        let password = match params.get_mut("password").map(Value::take) {
            Some(Value::String(password)) => zeroize::Zeroizing::new(password.into_bytes()),
            _ => return Err(CoreError::InvalidParams("password".into())),
        };
        let user = match params.get("userName") {
            None | Some(Value::Null) => None,
            Some(Value::String(user)) => Some(user.as_str()),
            _ => return Err(CoreError::InvalidParams("userName".into())),
        };
        let refused = |refusal: Refusal| Ok(Err(RegistryPasswordChange(Err(refusal.code()))));
        let Some(host) = RegistryHost::parse(required_string(&params, "host")?.trim()) else {
            return refused(Refusal::HostMalformed);
        };
        let credential = match RegistryCredential::new(user, &password) {
            Ok(credential) => credential,
            Err(RegistryCredentialMalformed::User) => return refused(Refusal::UserNameMalformed),
            Err(RegistryCredentialMalformed::Password) => {
                return refused(Refusal::PasswordMalformed);
            }
        };
        Ok(Ok(RegistryPasswordGive {
            registries: self.package_registries.clone(),
            host,
            credential,
            replaces,
        }))
    }

    pub fn plan_registry_password_removal(
        &self,
        params: &Value,
    ) -> Result<Result<RegistryPasswordRemove, RegistryPasswordChange>, CoreError> {
        let host = required_string(params, "host")?;
        Ok(match RegistryHost::parse(host.trim()) {
            Some(host) => Ok(RegistryPasswordRemove {
                registries: self.package_registries.clone(),
                host,
            }),
            None => Err(RegistryPasswordChange(Err(Refusal::HostMalformed.code()))),
        })
    }

    /// The answer to a change. What waited for a given password goes on.
    pub fn registry_password_changed(
        &mut self,
        change: RegistryPasswordChange,
    ) -> Result<Value, CoreError> {
        let mut answer = match &change.0 {
            Ok(host) => {
                self.environments_go_on_with_registry(host)?;
                json!({ "accepted": true })
            }
            Err(refusal) => json!({ "accepted": false, "refusal": refusal }),
        };
        answer["status"] = self.package_registry_status();
        Ok(answer)
    }

    /// The Projects whose tracked branch names `host`, or which wait for it.
    pub(crate) fn projects_with_registry(&self, host: &RegistryHost) -> BTreeSet<String> {
        let names = |project_id: &str| {
            lock(&self.package_registries.live)
                .named
                .get(project_id)
                .is_some_and(|named| named.names(host))
        };
        self.store
            .projects()
            .iter()
            .filter(|project| {
                names(&project.id)
                    || self
                        .registry_need(&project.id)
                        .is_some_and(|need| need.host == *host)
            })
            .map(|project| project.id.clone())
            .collect()
    }

    /// `packageRegistry.list`: everything but the passwords.
    pub fn package_registry_status(&self) -> Value {
        let (stored, unreadable) = {
            let live = lock(&self.package_registries.live);
            (live.stored.clone(), live.unreadable)
        };
        let mut waiting = BTreeMap::<RegistryHost, (Option<RegistryKind>, BTreeSet<&str>)>::new();
        for project in self.store.projects() {
            if let Some(need) = self.registry_need(&project.id)
                && !stored.contains_key(&need.host)
            {
                let entry = waiting.entry(need.host).or_default();
                entry.0 = entry.0.or(need.kind);
                entry.1.insert(&project.id);
            }
        }
        let registries = stored
            .iter()
            .map(|(host, registry)| {
                let projects = self.projects_with_registry(host);
                let kind = projects
                    .iter()
                    .find_map(|project| self.package_registries.kind_of(project, host));
                let mut shown = json!({
                    "host": host,
                    "state": registry.acceptance,
                    "sinceEpochMs": registry.since_epoch_ms,
                    "givenAtEpochMs": registry.given_at_epoch_ms,
                    "projectIds": projects,
                });
                if let Some(kind) = kind {
                    shown["kind"] = json!(kind);
                }
                shown
            })
            .collect::<Vec<_>>();
        let needed = waiting
            .into_iter()
            .map(|(host, (kind, projects))| {
                let mut shown = json!({ "host": host, "projectIds": projects });
                if let Some(kind) = kind {
                    shown["kind"] = json!(kind);
                }
                shown
            })
            .collect::<Vec<_>>();
        let mut status = json!({ "registries": registries, "needed": needed });
        if unreadable {
            status["storedUnreadable"] = json!(true);
        }
        status
    }
}
