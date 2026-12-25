//! Builds of the tracked branch that runs begin from. The server makes them
//! by itself while no run needs the engine, with nothing but the commands
//! that the Project's setup proved, and always from nothing: no error of an
//! earlier one is carried on, and nothing of a pull request is ever in one.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use termloop_domain::{
    BuiltWith, KeptBuild, KeptBuildOutcome, KeptBuildTry, KeptBuilds, ProjectRunCache,
    ProjectRunEnvironment, RunCacheVolume, RunWorkspaceStorage,
};
use termloop_invocation::PlaybookEvaluatorSetupOutcome as Outcome;
use termloop_observability::ContainerRunKind;
use termloop_teams_containers::cache::RunCacheMount;
use termloop_teams_containers::kept_tree::{BuiltTree, KeptTree};
use termloop_teams_containers::own_docker::OwnDocker;
use termloop_teams_containers::{RunContainer, RunContainerFailure, RunContainerRequest};

use super::cache_packages::BackgroundPlace;
use super::cache_warm_up::Building;
use super::run_commands::EndedRunContainer;
use super::workspace::Lease;
use crate::{CoreError, CoreRuntime};

const HOUR_MS: u64 = 60 * 60 * 1_000;
/// A Project is looked at this often at most, however fast its branch moves.
const TRY_EVERY_MS: u64 = HOUR_MS;
/// The same sources are tried again after a failure only then.
const FAILED_FOR_MS: u64 = 24 * HOUR_MS;
/// Raised with every change of what can be kept, as a build that could not be
/// kept before may be now.
const RULES: u32 = 1;
/// An older build is of no use to runs and goes. One that is still wanted is
/// made anew before that, also when the branch did not move.
const USED_FOR_MS: u64 = 7 * 24 * HOUR_MS;
const RENEWED_AFTER_MS: u64 = 6 * 24 * HOUR_MS;
/// A run whose commands took less has nothing to gain.
const WORTH: Duration = Duration::from_secs(60);
/// Before equal files are one, a large build can take most of it.
const FREE_DISK_MIN_MB: u64 = 25 * 1_024;

/// One build to run outside the core lock.
pub struct KeptBuildPlan {
    place: BackgroundPlace,
    environment: ProjectRunEnvironment,
    cache: RunCacheMount,
    volume: String,
    branch: String,
    made_with: BuiltWith,
    before: KeptBuilds,
    now: u64,
}

pub struct KeptBuildEnd {
    branch: String,
    commit: Option<String>,
    /// `None` when what is there already does.
    outcome: Option<KeptBuildOutcome>,
    size_mb: Option<u32>,
    made_with: Option<BuiltWith>,
    volume: String,
    leftover: Option<Arc<RunContainer>>,
}

impl KeptBuildEnd {
    /// One whose worker did not come back.
    pub fn lost() -> Self {
        Self {
            branch: String::new(),
            commit: None,
            outcome: Some(KeptBuildOutcome::Interrupted),
            size_mb: None,
            made_with: None,
            volume: String::new(),
            leftover: None,
        }
    }
}

impl KeptBuildPlan {
    pub fn project_id(&self) -> &str {
        &self.place.request.project_id
    }

    pub fn run_id(&self) -> &str {
        &self.place.request.run_id
    }

    /// Whether a build of this commit would only repeat an earlier one.
    fn is_known(&self, commit: &str) -> bool {
        let same = |last: &&KeptBuildTry| {
            last.commit.as_deref() == Some(commit) && last.made_with == self.made_with
        };
        let since = |at: u64| self.now.saturating_sub(at);
        self.before
            .last_try
            .as_ref()
            .filter(same)
            .is_some_and(|last| match last.outcome {
                KeptBuildOutcome::Kept => self.before.current.as_ref().is_some_and(|current| {
                    since(current.place.warmed_at_epoch_ms) < RENEWED_AFTER_MS
                }),
                KeptBuildOutcome::Failed => {
                    last.rules == Some(RULES) && since(last.at_epoch_ms) < FAILED_FOR_MS
                }
                KeptBuildOutcome::Interrupted => false,
            })
    }

    /// Blocking. Never call it under the core lock.
    pub fn run(self) -> KeptBuildEnd {
        let mut end = KeptBuildEnd {
            made_with: Some(self.made_with.clone()),
            volume: self.volume.clone(),
            branch: self.branch.clone(),
            ..KeptBuildEnd::lost()
        };
        let BackgroundPlace {
            provider,
            containers,
            request,
        } = &self.place;
        let Ok(workspace) = provider.prepare(request) else {
            return end;
        };
        end.commit = Some(workspace.commit.clone());
        if self.is_known(&workspace.commit) {
            end.outcome = None;
            return end;
        }
        let has_room = containers
            .machine()
            .and_then(|machine| containers.free_disk_mb(machine))
            .is_some_and(|free| free >= FREE_DISK_MIN_MB);
        if !has_room {
            return end;
        }
        let mut environment = self.environment;
        environment.setup_commands.push(self.made_with.build);
        let built = containers.build_tree(&RunContainerRequest {
            run_id: request.run_id.clone(),
            environment,
            source: PathBuf::from(&workspace.directory),
            git: containers.noting_no_git(provider.git_for_a_copy(request, &workspace)),
            cache: self.cache,
            tree: KeptTree::Fill(self.volume),
            makes_image: false,
            docker: OwnDocker::Off,
        });
        if built.kept_mb.is_some() {
            end.size_mb = built.kept_mb;
            end.outcome = Some(KeptBuildOutcome::Kept);
        } else if failed_itself(&built) {
            end.outcome = Some(KeptBuildOutcome::Failed);
        }
        end.leftover = built.leftover;
        end
    }
}

/// Whether it would end like that again. A command that did not come to run
/// says nothing about the sources.
fn failed_itself(built: &BuiltTree) -> bool {
    if built.gave_way {
        return false;
    }
    let ran_badly = |outcome: &Outcome| !matches!(outcome, Outcome::NotRun | Outcome::Exited(0));
    let mut outcomes = built.commands.iter().map(|command| &command.outcome);
    match built.failure {
        Some(failure) => failure == RunContainerFailure::DiskLimit,
        None => {
            outcomes.clone().any(ran_badly) || outcomes.all(|outcome| *outcome != Outcome::NotRun)
        }
    }
}

impl CoreRuntime {
    /// How a build of this Project is made now. `None` when it has no command
    /// that was proved to build it, or runs could not use what is kept.
    fn builds_with(&self, project_id: &str) -> Option<(ProjectRunEnvironment, BuiltWith)> {
        let environment = self.enabled_run_environment(project_id).ok()?;
        let on_disk = environment.effective_workspace_storage() == RunWorkspaceStorage::Disk;
        let pool = &self.playbook_evaluation.workspaces;
        if !on_disk || !pool.containers.as_ref()?.can_use_trees() {
            return None;
        }
        let proved = self
            .store
            .environment_automation(project_id)?
            .proved
            .as_ref()
            .filter(|proved| proved.image == environment.image)?;
        let made_with = BuiltWith {
            image: environment.image.clone(),
            setup_commands: environment.setup_commands.clone(),
            build: proved.build.clone(),
        };
        Some((environment, made_with))
    }

    /// Whether runs can still begin from it.
    fn is_usable(&self, project_id: &str, build: &KeptBuild, now: u64) -> bool {
        now.saturating_sub(build.place.warmed_at_epoch_ms) < USED_FOR_MS
            && self
                .builds_with(project_id)
                .is_some_and(|(_, made_with)| made_with == build.made_with)
    }

    /// What a run of this Project begins from.
    pub(super) fn kept_tree(&self, project_id: &str) -> KeptTree {
        let now = termloop_platform::current_epoch_ms();
        self.saved_run_cache(project_id)
            .and_then(|cache| cache.builds.as_ref()?.current.as_ref())
            .filter(|build| self.is_usable(project_id, build, now))
            .map_or(KeptTree::None, |build| KeptTree::ReadOnly {
                volume: build.place.volume.clone(),
                build: build.made_with.build.clone(),
            })
    }

    /// Remembers that a run had something to build.
    pub(super) fn note_wanted_build(&mut self, project_id: &str, container: &RunContainer) {
        let wants = container
            .worked()
            .is_some_and(|worked| worked >= WORTH || container.has_kept_tree());
        if !wants || self.builds_with(project_id).is_none() {
            return;
        }
        if let Some(mut cache) = self.saved_run_cache(project_id).cloned() {
            cache.builds.get_or_insert_default().wanted_at_epoch_ms =
                Some(termloop_platform::current_epoch_ms());
            // It is no more than a wish: the next run has it again.
            let _ = self.keep_run_cache(cache);
        }
    }

    /// Lets go of builds no run can begin from any more. Their volumes go
    /// with the next collection.
    fn drop_unusable_builds(&mut self, now: u64) {
        let unusable = |cache: &&ProjectRunCache| {
            let builds = cache.builds.as_ref();
            let current = builds.and_then(|builds| builds.current.as_ref());
            current.is_some_and(|build| !self.is_usable(&cache.project_id, build, now))
        };
        let caches = self.store.project_run_caches().iter();
        for mut cache in caches.filter(unusable).cloned().collect::<Vec<_>>() {
            if let Some(builds) = &mut cache.builds {
                builds.current = None;
            }
            let _ = self.keep_run_cache(cache);
        }
    }

    /// The next Project whose runs wait for a build of its branch, while
    /// nothing else is at work.
    pub fn begin_kept_build(&mut self, now: u64) -> Option<KeptBuildPlan> {
        // Without an engine nobody can say what is of use there.
        self.playbook_evaluation.workspaces.containers.as_ref()?;
        self.drop_unusable_builds(now);
        let is_due = |builds: &KeptBuilds| {
            builds.wanted_at_epoch_ms.is_some_and(|wanted| {
                builds.last_try.as_ref().is_none_or(|last| {
                    let waited = now.saturating_sub(last.at_epoch_ms) >= TRY_EVERY_MS;
                    wanted > last.at_epoch_ms && (waited || last.rules != Some(RULES))
                })
            })
        };
        let due = self.store.project_run_caches().iter().find_map(|cache| {
            let builds = cache.builds.as_ref().filter(|builds| is_due(builds))?;
            let (environment, made_with) = self.builds_with(&cache.project_id)?;
            let from = cache.current.clone()?;
            let project_id = cache.project_id.clone();
            Some((project_id, from, builds.clone(), environment, made_with))
        });
        let (project_id, from, before, environment, made_with) = due?;
        let place = self.background_place(&project_id, "branch-build", &from.branch)?;
        let volume = place.containers.tree_volume_name();
        let pool = &mut self.playbook_evaluation.workspaces;
        pool.leases.insert(
            place.request.run_id.clone(),
            Lease::for_warm_up(
                project_id.clone(),
                place.request.slot,
                place.request.commit.clone(),
                environment.clone(),
                from.volume.clone(),
                ContainerRunKind::BranchBuild,
            ),
        );
        pool.caches.building = Some(Building {
            project_id: project_id.clone(),
            volume: volume.clone(),
            since_epoch_ms: now,
        });
        Some(KeptBuildPlan {
            place,
            environment,
            cache: RunCacheMount::ReadOnly(from.volume),
            volume,
            branch: from.branch,
            made_with,
            before,
            now,
        })
    }

    /// Runs begin from the new build now, if there is one. Any other end
    /// leaves the earlier one.
    pub fn finish_kept_build(
        &mut self,
        project_id: &str,
        run_id: &str,
        end: KeptBuildEnd,
    ) -> Result<(), CoreError> {
        let ended_as = match end.outcome {
            None | Some(KeptBuildOutcome::Kept) => "succeeded",
            Some(KeptBuildOutcome::Failed) => "failed",
            Some(KeptBuildOutcome::Interrupted) => "interrupted",
        };
        self.note_lease_outcome(run_id, ended_as, None);
        let pool = &mut self.playbook_evaluation.workspaces;
        pool.caches.building = None;
        pool.caches.look_again();
        if let Some(container) = end.leftover {
            pool.ended_containers
                .push(EndedRunContainer::new(run_id, container));
        } else {
            self.end_evaluation_workspace_lease(run_id);
        }
        let known = self.builds_with(project_id).map(|(_, made_with)| made_with);
        let Some(mut cache) = self.saved_run_cache(project_id).cloned() else {
            return Ok(());
        };
        let now = termloop_platform::current_epoch_ms();
        let builds = cache.builds.get_or_insert_default();
        let Some(made_with) = end.made_with.or(known.clone()) else {
            return Ok(());
        };
        let Some(outcome) = end.outcome else {
            if let Some(last) = &mut builds.last_try {
                last.at_epoch_ms = now;
            }
            return self.keep_run_cache(cache);
        };
        // The setup may have proved something else meanwhile.
        if outcome == KeptBuildOutcome::Kept
            && known.as_ref() == Some(&made_with)
            && let Some(commit) = end.commit.clone()
        {
            builds.current = Some(KeptBuild {
                place: RunCacheVolume {
                    volume: end.volume,
                    branch: end.branch,
                    commit,
                    warmed_at_epoch_ms: now,
                    size_mb: end.size_mb,
                },
                made_with: made_with.clone(),
            });
        }
        builds.last_try = Some(KeptBuildTry {
            at_epoch_ms: now,
            commit: end.commit,
            made_with,
            outcome,
            rules: Some(RULES),
        });
        self.keep_run_cache(cache)
    }
}

#[cfg(test)]
mod tests;
