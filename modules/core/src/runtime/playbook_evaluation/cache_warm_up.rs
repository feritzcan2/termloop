//! Filling a Project's dependency cache. An admin starts a warm-up; it runs
//! the Project's own commands at the tip of a tracked branch, never a pull
//! request's code, and takes a workspace and a container place like any run.
//! It fills a new volume, which replaces the one runs read only when every
//! command succeeded. What no run reads any more is then removed.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use termloop_teams_containers::own_docker::OwnDocker;

use serde_json::{Value, json};
use termloop_domain::{
    ProjectRunCache, ProjectRunEnvironment, RunCacheCommand, RunCacheCommandOutcome,
    RunCacheVolume, RunCacheWarmUp, RunCacheWarmUpOutcome, RunPackage,
};
use termloop_invocation::{PlaybookEvaluatorSetupCommand, PlaybookEvaluatorSetupOutcome};
use termloop_observability::ContainerRunKind;
use termloop_platform::Cancellation;

use super::run_commands::EndedRunContainer;
use super::workspace::{
    EvaluationCommit, EvaluationWorkspaceProvider, EvaluationWorkspaceRequest, Lease,
};
use crate::package_registries::PackageRegistries;
use crate::{CoreError, CoreRuntime, required_string};
use termloop_teams_containers::cache::{RunCacheMount, WarmedCache};
use termloop_teams_containers::kept_tree::KeptTree;
use termloop_teams_containers::registry_relay::RegistryAccess;
use termloop_teams_containers::{
    CONTAINER_RUNTIME_UNAVAILABLE, ContainerRuntime, RUN_CACHE_MISSING, RunContainer,
    RunContainerFailure, RunContainerRequest,
};
use termloop_teams_registry::named::NamedRegistries;

/// The pause before volumes that could not be removed are tried again.
const COLLECTION_RETRY_MS: u64 = 60 * 1_000;

/// Why a warm-up did not start, beyond a run's own wait reasons.
const NO_WARM_UP_COMMANDS: &str = "noWarmUpCommands";
const BRANCH_NOT_TRACKED: &str = "branchNotTracked";
const ALREADY_WARMING: &str = "alreadyWarming";

/// What this daemon knows about caches beyond the saved records.
#[derive(Default)]
pub(crate) struct RunCaches {
    /// The warm-ups under way, by Project.
    pub(super) warming: HashMap<String, Warming>,
    /// The kept build under way.
    pub(super) building: Option<Building>,
    /// The volumes needed when the engine's were last compared. `None` before
    /// that, as after a restart: an earlier daemon may have left some.
    needed: Option<BTreeSet<String>>,
    collect_not_before_epoch_ms: u64,
}

impl RunCaches {
    /// A volume may be unneeded that no comparison has seen yet.
    pub(super) fn look_again(&mut self) {
        self.needed = None;
        self.collect_not_before_epoch_ms = 0;
    }
}

pub(super) struct Warming {
    pub(super) volume: String,
    pub(super) branch: String,
    pub(super) started_at_epoch_ms: u64,
    pub(super) environment: ProjectRunEnvironment,
}

pub(super) struct Building {
    pub(super) project_id: String,
    pub(super) volume: String,
    pub(super) since_epoch_ms: u64,
}

/// One warm-up to run outside the core lock.
pub struct CacheWarmUpPlan {
    provider: Arc<dyn EvaluationWorkspaceProvider>,
    containers: Arc<ContainerRuntime>,
    request: EvaluationWorkspaceRequest,
    environment: ProjectRunEnvironment,
    volume: String,
    registries: PackageRegistries,
    /// Those that runs needed beside what the commands fetch.
    packages: Vec<RunPackage>,
}

/// How a warm-up ended.
pub struct CacheWarmUpEnd {
    commit: Option<String>,
    outcome: RunCacheWarmUpOutcome,
    commands: Vec<RunCacheCommand>,
    packages: Vec<RunPackage>,
    size_mb: Option<u32>,
    leftover: Option<Arc<RunContainer>>,
}

impl CacheWarmUpEnd {
    /// One whose worker did not come back.
    pub fn lost() -> Self {
        Self {
            commit: None,
            outcome: RunCacheWarmUpOutcome::RunContainerFailed,
            commands: vec![],
            packages: vec![],
            size_mb: None,
            leftover: None,
        }
    }
}

impl CacheWarmUpPlan {
    pub fn project_id(&self) -> &str {
        &self.request.project_id
    }

    pub fn run_id(&self) -> &str {
        &self.request.run_id
    }

    /// Blocking: Git, the network, and a container for up to the Project's
    /// time per run. Never call it under the core lock.
    pub fn run(self) -> CacheWarmUpEnd {
        let Ok(workspace) = self.provider.prepare(&self.request) else {
            return CacheWarmUpEnd {
                outcome: RunCacheWarmUpOutcome::WorkspaceFailed,
                ..CacheWarmUpEnd::lost()
            };
        };
        let access = self.private_registries();
        let containers = match &access {
            Some(access) => {
                let time = Duration::from_secs(self.environment.total_seconds.into());
                let limited = self
                    .containers
                    .limited(&Cancellation::default(), Instant::now() + time);
                let Some(limited) = limited else {
                    return CacheWarmUpEnd {
                        outcome: RunCacheWarmUpOutcome::ContainerRuntimeUnavailable,
                        ..CacheWarmUpEnd::lost()
                    };
                };
                limited.reach_registries(Some(access.clone()));
                limited
            }
            None => self.containers.clone(),
        };
        let git = containers.noting_no_git(self.provider.git_for_a_copy(&self.request, &workspace));
        let project_id = self.request.project_id;
        let WarmedCache {
            failure,
            commands,
            packages,
            size_mb,
            leftover,
        } = containers.warm_up(
            &RunContainerRequest {
                run_id: self.request.run_id,
                environment: self.environment,
                source: PathBuf::from(&workspace.directory),
                git,
                cache: RunCacheMount::Fill(self.volume),
                makes_image: false,
                tree: KeptTree::None,
                docker: OwnDocker::Off,
            },
            &self.packages,
        );
        let succeeded = commands
            .iter()
            .all(|command| command.outcome == PlaybookEvaluatorSetupOutcome::Exited(0));
        let failed = commands
            .iter()
            .find(|command| command.outcome != PlaybookEvaluatorSetupOutcome::Exited(0))
            .filter(|_| failure != Some(RunContainerFailure::DiskLimit));
        self.registries.settle(
            &project_id,
            access.as_deref(),
            failed.map(|command| command.output.as_str()),
        );
        CacheWarmUpEnd {
            commit: Some(workspace.commit),
            outcome: match failure {
                Some(failure) => outcome_of(failure),
                None if succeeded => RunCacheWarmUpOutcome::Succeeded,
                None => RunCacheWarmUpOutcome::CommandFailed,
            },
            commands: commands.into_iter().map(recorded).collect(),
            packages,
            size_mb,
            leftover,
        }
    }

    /// What the tracked branch names now, with the passwords there are.
    fn private_registries(&self) -> Option<Arc<RegistryAccess>> {
        let EvaluationCommit::Landed { branch, .. } = &self.request.commit else {
            return None;
        };
        let project_id = &self.request.project_id;
        let (_, files) = self
            .provider
            .read_branch(project_id, &self.request.project_folder, branch)
            .ok()?;
        self.registries
            .note_named(project_id, NamedRegistries::of(&files));
        self.registries.access_of(project_id)
    }
}

fn outcome_of(failure: RunContainerFailure) -> RunCacheWarmUpOutcome {
    match failure {
        RunContainerFailure::RuntimeUnavailable => {
            RunCacheWarmUpOutcome::ContainerRuntimeUnavailable
        }
        RunContainerFailure::ImageMissing => RunCacheWarmUpOutcome::RunImageMissing,
        RunContainerFailure::DiskLimit => RunCacheWarmUpOutcome::RunDiskLimit,
        RunContainerFailure::NetworkUnavailable => RunCacheWarmUpOutcome::RunNetworkUnavailable,
        RunContainerFailure::ProxyImageMissing => RunCacheWarmUpOutcome::RunProxyImageMissing,
        RunContainerFailure::ProxyFailed => RunCacheWarmUpOutcome::RunProxyFailed,
        RunContainerFailure::CreateFailed
        | RunContainerFailure::CopyFailed
        | RunContainerFailure::CacheMissing => RunCacheWarmUpOutcome::RunContainerFailed,
    }
}

pub(super) fn recorded(command: PlaybookEvaluatorSetupCommand) -> RunCacheCommand {
    let (outcome, exit_code) = match command.outcome {
        PlaybookEvaluatorSetupOutcome::Exited(code) => (RunCacheCommandOutcome::Exited, Some(code)),
        PlaybookEvaluatorSetupOutcome::TimedOut => (RunCacheCommandOutcome::TimedOut, None),
        PlaybookEvaluatorSetupOutcome::NotRun => (RunCacheCommandOutcome::NotRun, None),
    };
    RunCacheCommand {
        command: command.command,
        outcome,
        exit_code,
        output: command.output,
    }
}

impl CoreRuntime {
    /// Starts a warm-up of the Project's cache, or names why none starts.
    pub fn begin_cache_warm_up(
        &mut self,
        params: &Value,
    ) -> Result<Result<CacheWarmUpPlan, &'static str>, CoreError> {
        let project_id = required_string(params, "projectId")?;
        let project_folder = self
            .store
            .projects()
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| PathBuf::from(&project.folder_path))
            .ok_or(CoreError::NotFound)?;
        Ok(self.plan_cache_warm_up(project_id, project_folder))
    }

    fn plan_cache_warm_up(
        &mut self,
        project_id: String,
        project_folder: PathBuf,
    ) -> Result<CacheWarmUpPlan, &'static str> {
        self.enabled_run_environment(&project_id)?;
        let saved = self
            .saved_run_environment(&project_id)
            .filter(|environment| environment.has_cache())
            .ok_or(NO_WARM_UP_COMMANDS)?;
        let environment = self.with_run_limits(saved.for_warm_up());
        let tracked_branches = self.tracked_branches(&project_id);
        let branch = match saved.warm_up_branch.as_deref() {
            None | Some("") => tracked_branches.first(),
            Some(chosen) => tracked_branches.iter().find(|branch| *branch == chosen),
        }
        .cloned()
        .ok_or(BRANCH_NOT_TRACKED)?;
        let is_set_up = self.sets_up_environment(&project_id);
        let pool = &mut self.playbook_evaluation.workspaces;
        if is_set_up || pool.caches.warming.contains_key(&project_id) {
            return Err(ALREADY_WARMING);
        }
        let containers = pool
            .containers
            .clone()
            .ok_or(CONTAINER_RUNTIME_UNAVAILABLE)?;
        let provider = pool.provider.clone().ok_or(CONTAINER_RUNTIME_UNAVAILABLE)?;
        let slot = self.place_for_container(&project_id)?;
        let packages = self
            .saved_run_cache(&project_id)
            .and_then(|cache| cache.packages.as_ref())
            .map(|packages| packages.kept.clone())
            .unwrap_or_default();
        let pool = &mut self.playbook_evaluation.workspaces;
        let run_id = format!("warm-up-{}", termloop_platform::generate_uuid_v4());
        let volume = containers.cache_volume_name();
        let commit = EvaluationCommit::Landed {
            branch: branch.clone(),
            commit: None,
            change: None,
        };
        pool.leases.insert(
            run_id.clone(),
            Lease::for_warm_up(
                project_id.clone(),
                slot,
                commit.clone(),
                environment.clone(),
                volume.clone(),
                ContainerRunKind::CacheWarmUp,
            ),
        );
        pool.caches.warming.insert(
            project_id.clone(),
            Warming {
                volume: volume.clone(),
                branch,
                started_at_epoch_ms: termloop_platform::current_epoch_ms(),
                environment: environment.clone(),
            },
        );
        Ok(CacheWarmUpPlan {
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
            volume,
            registries: self.package_registries.clone(),
            packages,
        })
    }

    /// Records how the warm-up ended. Its volume becomes what the Project's
    /// next runs read only when it succeeded and is still what an admin asked
    /// for; the earlier one stays otherwise.
    pub fn finish_cache_warm_up(
        &mut self,
        project_id: &str,
        run_id: &str,
        end: CacheWarmUpEnd,
    ) -> Result<(), CoreError> {
        self.note_lease_outcome(run_id, end.outcome, None);
        if let Some(container) = end.leftover {
            // The lease lasts until the server managed to remove it.
            self.playbook_evaluation
                .workspaces
                .ended_containers
                .push(EndedRunContainer::new(run_id, container));
        } else {
            self.end_evaluation_workspace_lease(run_id);
        }
        let Some(warmed) = self
            .playbook_evaluation
            .workspaces
            .caches
            .warming
            .remove(project_id)
        else {
            return Ok(());
        };
        let Some(saved) = self
            .saved_run_environment(project_id)
            .filter(|saved| saved.has_cache())
        else {
            // The Project has no cache any more, or is gone itself.
            return Ok(());
        };
        let unchanged = saved.enabled && {
            let wanted = saved.for_warm_up();
            wanted.runs_like(&warmed.environment)
                && wanted.warm_up_branch == warmed.environment.warm_up_branch
        };
        let outcome = match end.outcome {
            RunCacheWarmUpOutcome::Succeeded if !unchanged => {
                RunCacheWarmUpOutcome::ConfigurationChanged
            }
            outcome => outcome,
        };
        let now = termloop_platform::current_epoch_ms().max(warmed.started_at_epoch_ms);
        let current = match (outcome, &end.commit) {
            (RunCacheWarmUpOutcome::Succeeded, Some(commit)) => Some(RunCacheVolume {
                volume: warmed.volume,
                branch: warmed.branch.clone(),
                commit: commit.clone(),
                warmed_at_epoch_ms: now,
                size_mb: end.size_mb,
            }),
            _ => self
                .saved_run_cache(project_id)
                .and_then(|saved| saved.current.clone()),
        };
        let mut packages = self
            .saved_run_cache(project_id)
            .and_then(|saved| saved.packages.clone());
        if let Some(packages) = &mut packages
            && outcome == RunCacheWarmUpOutcome::Succeeded
        {
            // What did not come this time is not in there.
            packages.kept = end.packages;
        }
        let builds = self
            .saved_run_cache(project_id)
            .and_then(|saved| saved.builds.clone());
        self.store
            .record_project_run_cache(
                &self.write_authority,
                ProjectRunCache {
                    project_id: project_id.to_owned(),
                    current,
                    last_warm_up: RunCacheWarmUp {
                        branch: warmed.branch,
                        commit: end.commit,
                        started_at_epoch_ms: warmed.started_at_epoch_ms,
                        finished_at_epoch_ms: now,
                        outcome,
                        commands: end.commands,
                    },
                    packages,
                    builds,
                },
            )
            .map_err(crate::store_error)?;
        if outcome == RunCacheWarmUpOutcome::Succeeded {
            self.retry_waiting_evaluations(|reason, waiting_project| {
                reason == RUN_CACHE_MISSING && waiting_project == project_id
            });
            self.retry_waiting_fixers(|request| {
                request.project_id == project_id && request.waits_for(RUN_CACHE_MISSING)
            });
        }
        Ok(())
    }

    /// What a run of this Project finds at `/cache`.
    pub(super) fn run_cache_mount(&self, project_id: &str) -> RunCacheMount {
        if !self
            .saved_run_environment(project_id)
            .is_some_and(ProjectRunEnvironment::has_cache)
        {
            return RunCacheMount::None;
        }
        self.saved_run_cache(project_id)
            .and_then(|cache| cache.current.as_ref())
            .map_or(RunCacheMount::Empty, |current| {
                RunCacheMount::ReadOnly(current.volume.clone())
            })
    }

    /// The cache as clients see it.
    pub(crate) fn run_cache_status(&self, project_id: &str) -> Value {
        let mut status = json!({ "branches": self.tracked_branches(project_id) });
        if let Some(warming) = self
            .playbook_evaluation
            .workspaces
            .caches
            .warming
            .get(project_id)
        {
            status["warmingSinceEpochMs"] = json!(warming.started_at_epoch_ms);
        }
        let building = &self.playbook_evaluation.workspaces.caches.building;
        if let Some(building) = building
            .as_ref()
            .filter(|build| build.project_id == project_id)
        {
            status["buildingSinceEpochMs"] = json!(building.since_epoch_ms);
        }
        if let Some(cache) = self.saved_run_cache(project_id) {
            if let Some(current) = &cache.current {
                status["current"] = json!({
                    "branch": current.branch,
                    "commit": current.commit,
                    "warmedAtEpochMs": current.warmed_at_epoch_ms,
                });
                if let Some(size_mb) = current.size_mb {
                    status["current"]["sizeMb"] = json!(size_mb);
                }
            }
            if let Some(build) = cache.builds.as_ref().and_then(|kept| kept.current.as_ref()) {
                let place = &build.place;
                status["keptBuild"] = json!({
                    "branch": place.branch,
                    "commit": place.commit,
                    "builtAtEpochMs": place.warmed_at_epoch_ms,
                });
                if let Some(size_mb) = place.size_mb {
                    status["keptBuild"]["sizeMb"] = json!(size_mb);
                }
            }
            status["lastWarmUp"] = json!(cache.last_warm_up);
        }
        status
    }

    /// Whether the engine may hold cache volumes nobody needs. When it does,
    /// the caller lists them, asks which are unneeded, and removes those.
    /// Not while a setup is under way, which may have made a second one.
    pub fn cache_collection_is_due(&mut self) -> bool {
        if self.playbook_evaluation.workspaces.set_up.is_some() {
            return false;
        }
        let needed = self.needed_cache_volumes();
        let now = termloop_platform::current_epoch_ms();
        let caches = &mut self.playbook_evaluation.workspaces.caches;
        let due = caches
            .needed
            .as_ref()
            .is_none_or(|earlier| !earlier.is_subset(&needed));
        if !due {
            // One needed only from now on is noticed when it no longer is.
            caches.needed = Some(needed);
            return false;
        }
        if now < caches.collect_not_before_epoch_ms {
            return false;
        }
        // Also keeps a second caller from doing the same meanwhile.
        caches.collect_not_before_epoch_ms = now.saturating_add(COLLECTION_RETRY_MS);
        true
    }

    /// Those of `listed` that no run reads, no Project has as its cache, and
    /// no warm-up fills. `listed` was read before this call, so a volume made
    /// since is never in it. None while a setup is under way.
    pub fn unneeded_cache_volumes(&self, listed: Vec<String>) -> Vec<String> {
        if self.playbook_evaluation.workspaces.set_up.is_some() {
            return vec![];
        }
        let needed = self.needed_cache_volumes();
        listed
            .into_iter()
            .filter(|volume| !needed.contains(volume))
            .collect()
    }

    /// Every unneeded volume is gone.
    pub fn cache_collection_succeeded(&mut self) {
        let needed = self.needed_cache_volumes();
        let caches = &mut self.playbook_evaluation.workspaces.caches;
        caches.needed = Some(needed);
        caches.collect_not_before_epoch_ms = 0;
    }

    fn needed_cache_volumes(&self) -> BTreeSet<String> {
        let pool = &self.playbook_evaluation.workspaces;
        self.store
            .project_run_caches()
            .iter()
            .flat_map(|cache| {
                let kept = cache.builds.as_ref().and_then(|kept| kept.current.as_ref());
                let volumes = [cache.current.as_ref(), kept.map(|kept| &kept.place)];
                volumes.into_iter().flatten()
            })
            .map(|place| place.volume.clone())
            .chain(
                pool.caches
                    .building
                    .iter()
                    .map(|build| build.volume.clone()),
            )
            .chain(pool.leases.values().filter_map(|lease| lease.cache.clone()))
            .chain(
                pool.caches
                    .warming
                    .values()
                    .map(|warming| warming.volume.clone()),
            )
            .collect()
    }

    /// The Project's run environment as an admin saved it, on or off.
    pub(crate) fn saved_run_environment(&self, project_id: &str) -> Option<&ProjectRunEnvironment> {
        self.store
            .project_run_environments()
            .iter()
            .find(|environment| environment.project_id == project_id)
    }

    pub(super) fn saved_run_cache(&self, project_id: &str) -> Option<&ProjectRunCache> {
        self.store
            .project_run_caches()
            .iter()
            .find(|cache| cache.project_id == project_id)
    }

    /// The branches the Project's sources track, each once.
    pub(in crate::runtime::playbook_evaluation) fn tracked_branches(
        &self,
        project_id: &str,
    ) -> Vec<String> {
        let mut branches = Vec::new();
        for branch in self
            .store
            .task_source_configurations()
            .iter()
            .filter(|source| source.project_id == project_id)
            .flat_map(|source| &source.tracked_branches)
        {
            if !branches.contains(branch) {
                branches.push(branch.clone());
            }
        }
        branches
    }
}

#[cfg(test)]
mod tests;
