//! Packages that runs needed and the Project's cache did not hold. The server
//! fetches them by name into a new cache once nothing else is at work, so the
//! next runs of every pull request have them. A run gives nothing but names.

use std::path::PathBuf;
use std::sync::Arc;

use termloop_domain::{ProjectRunCache, RunCacheVolume, RunNetwork, RunPackage};
use termloop_teams_containers::cache::RunCacheMount;
use termloop_teams_containers::kept_tree::KeptTree;
use termloop_teams_containers::own_docker::OwnDocker;
use termloop_teams_containers::packages::AddedPackages;
use termloop_teams_containers::{ContainerRuntime, RunContainer, RunContainerRequest};

use super::cache_warm_up::Warming;
use super::run_commands::EndedRunContainer;
use super::workspace::{
    EvaluationCommit, EvaluationWorkspaceProvider, EvaluationWorkspaceRequest, Lease,
};
use crate::{CoreError, CoreRuntime};

/// A Project's cache is added to at most this often.
pub(super) const FETCH_EVERY_MS: u64 = 60 * 60 * 1_000;

/// One fetch to run outside the core lock.
pub struct PackageFetchPlan {
    provider: Arc<dyn EvaluationWorkspaceProvider>,
    containers: Arc<ContainerRuntime>,
    request: EvaluationWorkspaceRequest,
    environment: termloop_domain::ProjectRunEnvironment,
    from: RunCacheVolume,
    volume: String,
    packages: Vec<RunPackage>,
}

pub struct PackageFetchEnd {
    from: Option<RunCacheVolume>,
    asked: Vec<RunPackage>,
    /// `None` when there is no new cache.
    fetched: Option<Vec<RunPackage>>,
    leftover: Option<Arc<RunContainer>>,
}

impl PackageFetchEnd {
    /// One whose worker did not come back.
    pub fn lost() -> Self {
        Self {
            from: None,
            asked: vec![],
            fetched: None,
            leftover: None,
        }
    }
}

impl PackageFetchPlan {
    pub fn project_id(&self) -> &str {
        &self.request.project_id
    }

    pub fn run_id(&self) -> &str {
        &self.request.run_id
    }

    /// Blocking. Never call it under the core lock.
    pub fn run(self) -> PackageFetchEnd {
        // The branch says which package managers and lock files there are.
        let Ok(workspace) = self.provider.prepare(&self.request) else {
            return PackageFetchEnd::lost();
        };
        let AddedPackages { fetched, leftover } = self.containers.add_packages(
            &RunContainerRequest {
                run_id: self.request.run_id,
                environment: self.environment,
                source: PathBuf::from(&workspace.directory),
                git: None,
                cache: RunCacheMount::Refill {
                    volume: self.volume,
                    from: self.from.volume.clone(),
                },
                makes_image: false,
                tree: KeptTree::None,
                docker: OwnDocker::Off,
            },
            &self.packages,
        );
        PackageFetchEnd {
            from: Some(self.from),
            asked: self.packages,
            fetched: fetched.ok(),
            leftover,
        }
    }
}

impl CoreRuntime {
    /// Remembers what a run had to download.
    pub(super) fn note_missing_packages(&mut self, project_id: &str, missing: Vec<RunPackage>) {
        let Some(mut cache) = self
            .saved_run_cache(project_id)
            .filter(|cache| cache.current.is_some() && !missing.is_empty())
            .cloned()
        else {
            return;
        };
        if cache.packages.get_or_insert_default().want(missing) {
            // It is no more than a wish: the next run has it again.
            let _ = self.keep_run_cache(cache);
        }
    }

    pub(super) fn keep_run_cache(&mut self, cache: ProjectRunCache) -> Result<(), CoreError> {
        self.store
            .record_project_run_cache(&self.write_authority, cache)
            .map_err(crate::store_error)
    }

    /// The next Project whose cache lacks something, while nothing else is at
    /// work.
    pub fn begin_package_fetch(&mut self, now: u64) -> Option<PackageFetchPlan> {
        let pool = &self.playbook_evaluation.workspaces;
        let slot = pool.background_slot()?;
        let (containers, provider) = (pool.containers.clone()?, pool.provider.clone()?);
        if pool.set_up.is_some() || self.engine_is_restarting() {
            return None;
        }
        let (project_id, from, packages) =
            self.store.project_run_caches().iter().find_map(|cache| {
                let packages = cache.packages.as_ref()?;
                let is_due = !packages.wanted.is_empty()
                    && packages
                        .fetched_at_epoch_ms
                        .is_none_or(|at| now.saturating_sub(at) >= FETCH_EVERY_MS)
                    && self
                        .saved_run_environment(&cache.project_id)
                        .is_some_and(|saved| {
                            saved.enabled
                                && saved.has_cache()
                                && saved.effective_warm_up_network() != RunNetwork::None
                        });
                is_due.then(|| {
                    let from = cache.current.clone()?;
                    Some((cache.project_id.clone(), from, packages.wanted.clone()))
                })?
            })?;
        let project_folder = self
            .store
            .projects()
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| PathBuf::from(&project.folder_path))?;
        let mut environment =
            self.with_run_limits(self.saved_run_environment(&project_id)?.for_warm_up());
        environment.setup_commands.clear();
        let run_id = format!("packages-{}", termloop_platform::generate_uuid_v4());
        let volume = containers.cache_volume_name();
        let commit = EvaluationCommit::Landed {
            branch: from.branch.clone(),
            commit: None,
            change: None,
        };
        let tracked_branches = self.tracked_branches(&project_id);
        let pool = &mut self.playbook_evaluation.workspaces;
        pool.leases.insert(
            run_id.clone(),
            Lease::for_warm_up(
                project_id.clone(),
                slot,
                commit.clone(),
                environment.clone(),
                volume.clone(),
                false,
            ),
        );
        pool.caches.warming.insert(
            project_id.clone(),
            Warming {
                volume: volume.clone(),
                branch: from.branch.clone(),
                started_at_epoch_ms: now,
                environment: environment.clone(),
            },
        );
        Some(PackageFetchPlan {
            provider,
            containers,
            request: EvaluationWorkspaceRequest {
                run_id,
                project_id,
                slot,
                project_folder,
                repository: None,
                pull_request_number: None,
                commit,
                tracked_branches,
                merged_as: None,
                target_branch: None,
                known_bases: Vec::new(),
            },
            environment,
            from,
            volume,
            packages,
        })
    }

    /// The new volume takes the place of the one it began with, unless another
    /// cache did so meanwhile.
    pub fn finish_package_fetch(
        &mut self,
        project_id: &str,
        run_id: &str,
        end: PackageFetchEnd,
    ) -> Result<(), CoreError> {
        let outcome = match &end.fetched {
            Some(_) => termloop_domain::RunCacheWarmUpOutcome::Succeeded,
            None => termloop_domain::RunCacheWarmUpOutcome::RunContainerFailed,
        };
        self.note_lease_outcome(run_id, outcome, None);
        let pool = &mut self.playbook_evaluation.workspaces;
        let warmed = pool.caches.warming.remove(project_id);
        pool.caches.look_again();
        if let Some(container) = end.leftover {
            pool.ended_containers
                .push(EndedRunContainer::new(run_id, container));
        } else {
            self.end_evaluation_workspace_lease(run_id);
        }
        let Some(mut cache) = self.saved_run_cache(project_id).cloned() else {
            return Ok(());
        };
        let now = termloop_platform::current_epoch_ms();
        let is_same = end.from.is_some() && cache.current == end.from;
        let packages = cache.packages.get_or_insert_default();
        match (end.fetched, warmed) {
            (Some(fetched), Some(warmed)) if is_same => {
                let has_new = !fetched.is_empty();
                packages.have(&end.asked, fetched, now);
                // Without a new package the old volume does as well.
                if has_new && let Some(current) = &mut cache.current {
                    current.volume = warmed.volume;
                }
            }
            _ => packages.fetched_at_epoch_ms = Some(now),
        }
        self.keep_run_cache(cache)
    }
}

#[cfg(test)]
mod tests;
