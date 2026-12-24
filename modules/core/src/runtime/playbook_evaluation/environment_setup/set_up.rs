//! Doing what a proposal says: the image, the dependency cache, a trial,
//! and only then, in one commit, the environment itself.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use termloop_domain::{
    ENVIRONMENT_SETUP_OUTPUT_MAX_BYTES, EnvironmentBuild, EnvironmentBuildOutcome,
    EnvironmentSetup, EnvironmentSetupFailure as Failure, EnvironmentSetupState,
    EnvironmentSetupStep, ProjectRunCache, ProjectRunEnvironment, RunCacheVolume, RunCacheWarmUp,
    RunCacheWarmUpOutcome, RunEnvironmentSource, RunNetwork, may_not_be_public,
};
use termloop_platform::Cancellation;

use super::{DetectedEnvironment, Proposal};
use crate::package_registries::{PackageRegistries, RegistryNeed};
use crate::runtime::playbook_evaluation::cache_warm_up::recorded;
use crate::runtime::playbook_evaluation::run_commands::EndedRunContainer;
use crate::runtime::playbook_evaluation::run_container::cache::RunCacheMount;
use crate::runtime::playbook_evaluation::run_container::images::ImageFailure;
use crate::runtime::playbook_evaluation::run_container::trial::{TrialFailure, Tried};
use crate::runtime::playbook_evaluation::run_container::{
    ContainerRuntime, RunContainer, RunContainerFailure, RunContainerRequest,
};
use crate::runtime::playbook_evaluation::workspace::engine_places::ENGINE_RESTARTING;
use crate::runtime::playbook_evaluation::workspace::{
    EvaluationCommit, EvaluationWorkspaceFailure, EvaluationWorkspaceProvider,
    EvaluationWorkspaceRequest, Lease,
};
use crate::{CoreError, CoreRuntime, store_error};

const TOTAL_TIME: Duration = Duration::from_secs(60 * 60);
const BUILDER_COMMAND_SECONDS: u32 = 30 * 60;

const PROPOSAL_CHANGED: &str = "proposalChanged";
const ALREADY_RUNNING: &str = "alreadyRunning";
const SERVER_BUSY: &str = "serverBusy";
const NOT_ENOUGH_DISK: &str = "notEnoughDisk";
const NOT_POSSIBLE: &str = "notPossible";
const NOT_RUNNING: &str = "notRunning";

/// The setup under way on this server. There is one at a time: two would
/// share the machine an image is made on.
pub(crate) struct RunningSetup {
    record: EnvironmentSetup,
    run_id: String,
    cancelled: Cancellation,
    image: String,
    /// What was saved when it began.
    replaces: Option<ProjectRunEnvironment>,
    /// What the automatic one tries. `None` for one an admin pressed for.
    pub(super) tries: Option<Tries>,
}

/// What is remembered once an automatic setup worked.
#[derive(Clone)]
pub(super) struct Tries {
    pub(super) source: RunEnvironmentSource,
    pub(super) dependencies: String,
}

/// One setup to run outside the core lock.
pub struct EnvironmentSetupPlan {
    provider: Arc<dyn EvaluationWorkspaceProvider>,
    containers: Arc<ContainerRuntime>,
    cancelled: Cancellation,
    request: EvaluationWorkspaceRequest,
    volume: String,
    proposal: Proposal,
    registries: PackageRegistries,
    /// Then a Project that does not build has no environment of this kind.
    must_build: bool,
}

/// How it ended.
pub struct EnvironmentSetupEnd {
    result: Result<Made, Ended>,
    leftover: Option<Arc<RunContainer>>,
}

struct Made {
    environment: ProjectRunEnvironment,
    cache: Option<ProjectRunCache>,
    build: Option<EnvironmentBuild>,
}

pub(super) enum Ended {
    Cancelled,
    Failed(Failure, Option<String>),
    /// The packages are behind a password.
    Registry(RegistryNeed, Option<String>),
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

impl From<Failure> for Ended {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure, None)
    }
}

impl EnvironmentSetupEnd {
    /// One whose worker did not come back.
    pub fn lost() -> Self {
        Self {
            result: Err(Failure::ContainerFailed.into()),
            leftover: None,
        }
    }
}

impl EnvironmentSetupPlan {
    pub fn project_id(&self) -> &str {
        &self.request.project_id
    }

    pub fn run_id(&self) -> &str {
        &self.request.run_id
    }

    pub fn cancellation(&self) -> Cancellation {
        self.cancelled.clone()
    }

    /// Blocking, for up to an hour. `reached` is told of each step after the
    /// first.
    pub fn run(self, reached: impl Fn(EnvironmentSetupStep)) -> EnvironmentSetupEnd {
        let ends_at = Instant::now() + TOTAL_TIME;
        let mut leftover = None;
        let result = self.work(ends_at, &reached, &mut leftover);
        EnvironmentSetupEnd {
            // Whatever a step says of itself, this is why it ended.
            result: if self.cancelled.is_cancelled() {
                Err(Ended::Cancelled)
            } else if result.is_err() && Instant::now() >= ends_at {
                Err(Failure::TimedOut.into())
            } else {
                result
            },
            leftover,
        }
    }

    fn work(
        &self,
        ends_at: Instant,
        reached: &impl Fn(EnvironmentSetupStep),
        leftover: &mut Option<Arc<RunContainer>>,
    ) -> Result<Made, Ended> {
        let containers = self
            .containers
            .limited(&self.cancelled, ends_at)
            .ok_or(Failure::ContainerRuntimeUnavailable)?;
        let proposal = &self.proposal;
        // Every run needs it as well.
        containers
            .ensure_proxy_image()
            .map_err(|failure| image_failed(failure, Failure::DownloadFailed))?;
        self.goes_on()?;
        let workspace = self
            .provider
            .prepare(&self.request)
            .map_err(|failure| match failure {
                EvaluationWorkspaceFailure::StorageFailed => Failure::DiskLimit,
                _ => Failure::RepositoryUnreadable,
            })?;
        containers
            .make_environment_image(
                &proposal.image_hash,
                &proposal.plan,
                &RunContainerRequest {
                    run_id: self.request.run_id.clone(),
                    environment: builder_environment(proposal),
                    // A recipe's commands need nothing of the repository.
                    source: PathBuf::new(),
                    cache: RunCacheMount::None,
                    makes_image: true,
                },
            )
            .map_err(|failure| image_failed(failure, Failure::ImageFailed))?;

        self.goes_on()?;
        reached(EnvironmentSetupStep::Cache);
        let mut request = RunContainerRequest {
            run_id: self.request.run_id.clone(),
            environment: proposal.environment.for_warm_up(),
            source: PathBuf::from(&workspace.directory),
            cache: RunCacheMount::Fill(self.volume.clone()),
            makes_image: false,
        };
        let mut cache = None;
        if proposal.environment.has_cache() {
            self.goes_on()?;
            let access = self.registries.access_of(&self.request.project_id);
            if let Some(access) = &access {
                containers.reach_registries(access.clone());
            }
            let started = termloop_platform::current_epoch_ms();
            let warmed = containers.warm_up(&request);
            *leftover = warmed.leftover;
            let commands = warmed
                .commands
                .into_iter()
                .map(recorded)
                .collect::<Vec<_>>();
            let failed = commands
                .iter()
                .find(|command| command.exit_code != Some(0))
                .filter(|_| warmed.failure != Some(RunContainerFailure::DiskLimit));
            let need = self.registries.settle(
                &self.request.project_id,
                access.as_deref(),
                failed.map(|command| command.output.as_str()),
            );
            if let Some(failed) = failed {
                let output = kept(&format!("{}\n{}", failed.command, failed.output));
                return Err(match need {
                    Some(need) => Ended::Registry(need, output),
                    None => Ended::Failed(Failure::CacheFailed, output),
                });
            }
            if let Some(failure) = warmed.failure {
                return Err(container_failed(failure).into());
            }
            let finished = termloop_platform::current_epoch_ms().max(started);
            cache = Some(ProjectRunCache {
                project_id: self.request.project_id.clone(),
                current: Some(RunCacheVolume {
                    volume: self.volume.clone(),
                    branch: proposal.branch.clone(),
                    commit: workspace.commit.clone(),
                    warmed_at_epoch_ms: finished,
                }),
                last_warm_up: RunCacheWarmUp {
                    branch: proposal.branch.clone(),
                    commit: Some(workspace.commit),
                    started_at_epoch_ms: started,
                    finished_at_epoch_ms: finished,
                    outcome: RunCacheWarmUpOutcome::Succeeded,
                    commands,
                },
            });
        }

        self.goes_on()?;
        reached(EnvironmentSetupStep::Trial);
        request.environment = proposal.environment.for_commands();
        request.cache = match cache {
            Some(_) => RunCacheMount::ReadOnly(self.volume.clone()),
            None => RunCacheMount::None,
        };
        let trial = containers.try_out(
            &request,
            &proposal.recipe.probes,
            proposal.recipe.build.as_deref(),
        );
        *leftover = trial.leftover;
        let tried = trial.result.map_err(|failure| match failure {
            TrialFailure::Container(failure) => container_failed(failure).into(),
            TrialFailure::Tool(output) => Ended::Failed(Failure::ToolFailed, kept(&output)),
            TrialFailure::Install(output) => Ended::Failed(Failure::InstallFailed, kept(&output)),
        })?;
        let build = tried.map(build_of);
        if let Some(build) = &build
            && self.must_build
            && build.outcome != EnvironmentBuildOutcome::Succeeded
        {
            let output = build.output.clone().unwrap_or_default();
            return Err(Ended::Failed(
                Failure::BuildFailed,
                kept(&format!("{}\n{output}", build.command)),
            ));
        }
        if leftover.is_some() {
            return Err(Failure::ContainerFailed.into());
        }
        Ok(Made {
            environment: proposal.environment.clone(),
            cache,
            build,
        })
    }

    fn goes_on(&self) -> Result<(), Ended> {
        if self.cancelled.is_cancelled() {
            return Err(Ended::Cancelled);
        }
        Ok(())
    }
}

/// The builder reaches the internet, and only when it fetches something.
pub(super) fn builder_environment(proposal: &Proposal) -> ProjectRunEnvironment {
    let fetches = proposal.plan.fetches();
    ProjectRunEnvironment {
        setup_commands: vec![],
        network: if fetches {
            RunNetwork::Internet
        } else {
            RunNetwork::None
        },
        command_timeout_seconds: BUILDER_COMMAND_SECONDS,
        total_seconds: termloop_domain::RUN_TOTAL_MAX_SECONDS,
        ..proposal.environment.for_warm_up()
    }
}

fn image_failed(failure: ImageFailure, otherwise: Failure) -> Ended {
    match failure {
        ImageFailure::RuntimeUnavailable => Failure::ContainerRuntimeUnavailable.into(),
        ImageFailure::NoSpace => Failure::NoSpace.into(),
        ImageFailure::TooLarge => Failure::DiskLimit.into(),
        ImageFailure::Download(output) => Ended::Failed(Failure::DownloadFailed, kept(&output)),
        ImageFailure::Failed(output) => Ended::Failed(otherwise, kept(&output)),
    }
}

fn container_failed(failure: RunContainerFailure) -> Failure {
    match failure {
        RunContainerFailure::RuntimeUnavailable => Failure::ContainerRuntimeUnavailable,
        RunContainerFailure::DiskLimit => Failure::DiskLimit,
        _ => Failure::ContainerFailed,
    }
}

fn build_of(tried: Tried) -> EnvironmentBuild {
    let outcome = match tried.code {
        Some(0) => EnvironmentBuildOutcome::Succeeded,
        Some(_) => EnvironmentBuildOutcome::Failed,
        None => EnvironmentBuildOutcome::TimedOut,
    };
    EnvironmentBuild {
        command: tried.command,
        output: (outcome != EnvironmentBuildOutcome::Succeeded)
            .then(|| kept(&tried.output))
            .flatten(),
        outcome,
    }
}

const WITHHELD_LINE: &str = "[a line that may hold a secret was left out]";
const WITHHELD: &str = "The output may hold a secret, so it is not kept.";

/// The end of `output`, without the lines that look like they hold a secret.
/// It says where one was, so that nobody looks for a reason that is not there.
pub(super) fn kept(output: &str) -> Option<String> {
    let mut lines = output
        .lines()
        .map(|line| {
            if may_not_be_public(line) {
                WITHHELD_LINE
            } else {
                line
            }
        })
        .collect::<Vec<_>>();
    lines.dedup_by(|later, earlier| *later == WITHHELD_LINE && later == earlier);
    let text = lines.join("\n");
    // One that goes over several lines, like a private key.
    if may_not_be_public(&text) || output.contains("-----BEGIN ") {
        return Some(WITHHELD.into());
    }
    let mut start = text
        .len()
        .saturating_sub(ENVIRONMENT_SETUP_OUTPUT_MAX_BYTES);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let end = text[start..].trim();
    (!end.is_empty()).then(|| end.to_owned())
}

impl CoreRuntime {
    /// Begins the setup of what `detected` just found, when that is what the
    /// admin saw, or names why not.
    pub fn begin_environment_set_up(
        &mut self,
        project_id: &str,
        proposal_hash: &str,
        detected: DetectedEnvironment,
    ) -> Result<Result<EnvironmentSetupPlan, &'static str>, CoreError> {
        if let Some(refusal) = self.environment_set_up_refusal(project_id) {
            return Ok(Err(refusal));
        }
        self.note_named_registries(project_id, detected.registries);
        let Some(proposal) = detected.proposal else {
            return Ok(Err(NOT_POSSIBLE));
        };
        // Also what somebody saved since the server looked.
        if proposal.hash != proposal_hash
            || self.saved_run_environment(project_id) != proposal.replaces.as_ref()
        {
            return Ok(Err(PROPOSAL_CHANGED));
        }
        self.start_environment_set_up(project_id, proposal, None)
    }

    pub(super) fn start_environment_set_up(
        &mut self,
        project_id: &str,
        proposal: Proposal,
        tries: Option<Tries>,
    ) -> Result<Result<EnvironmentSetupPlan, &'static str>, CoreError> {
        let project_folder = self.project_folder(project_id)?;
        if !proposal.has_room {
            return Ok(Err(NOT_ENOUGH_DISK));
        }
        let pool = &self.playbook_evaluation.workspaces;
        let (Some(containers), Some(provider)) = (pool.containers.clone(), pool.provider.clone())
        else {
            return Ok(Err(NOT_POSSIBLE));
        };
        let slot = match self.place_for_container(project_id) {
            Ok(slot) => slot,
            Err(ENGINE_RESTARTING) => return Ok(Err(ENGINE_RESTARTING)),
            Err(_) => return Ok(Err(SERVER_BUSY)),
        };
        let run_id = format!("set-up-{}", termloop_platform::generate_uuid_v4());
        let volume = containers.cache_volume_name();
        let commit = EvaluationCommit::Landed {
            branch: proposal.branch.clone(),
            commit: Some(proposal.commit.clone()),
            change: None,
        };
        let record = EnvironmentSetup {
            project_id: project_id.to_owned(),
            state: EnvironmentSetupState::Running,
            step: EnvironmentSetupStep::Image,
            started_at_epoch_ms: termloop_platform::current_epoch_ms(),
            finished_at_epoch_ms: None,
            failure: None,
            output: None,
            tools: proposal.recipe.tools.clone(),
            build: None,
            source: tries.as_ref().map(|tries| tries.source),
        };
        // Recorded first: a restart then finds what it ended.
        self.store
            .keep_environment_setup(&self.write_authority, record.clone(), None)
            .map_err(store_error)?;
        let must_build = tries.as_ref().is_some_and(|tries| tries.source.is_tried());
        let cancelled = Cancellation::default();
        let tracked_branches = self.tracked_branches(project_id);
        let pool = &mut self.playbook_evaluation.workspaces;
        pool.leases.insert(
            run_id.clone(),
            Lease::for_warm_up(
                project_id.to_owned(),
                slot,
                commit.clone(),
                proposal.environment.for_warm_up(),
                volume.clone(),
                true,
            ),
        );
        pool.set_up = Some(RunningSetup {
            record,
            run_id: run_id.clone(),
            cancelled: cancelled.clone(),
            image: proposal.environment.image.clone(),
            replaces: proposal.replaces.clone(),
            tries,
        });
        Ok(Ok(EnvironmentSetupPlan {
            provider,
            containers,
            cancelled,
            request: EvaluationWorkspaceRequest {
                run_id,
                project_id: project_id.to_owned(),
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
            volume,
            registries: self.package_registries.clone(),
            must_build,
            proposal,
        }))
    }

    /// Why none could begin now, whatever the repository says.
    pub fn environment_set_up_refusal(&self, project_id: &str) -> Option<&'static str> {
        let running = self.playbook_evaluation.workspaces.set_up.as_ref()?;
        Some(if running.record.project_id == project_id {
            ALREADY_RUNNING
        } else {
            SERVER_BUSY
        })
    }

    pub(in crate::runtime::playbook_evaluation) fn sets_up_environment(
        &self,
        project_id: &str,
    ) -> bool {
        self.environment_set_up_refusal(project_id) == Some(ALREADY_RUNNING)
    }

    /// Calls it off. It ends a little later, once nothing of it runs.
    pub fn cancel_environment_set_up(&self, project_id: &str) -> Result<(), &'static str> {
        self.playbook_evaluation
            .workspaces
            .set_up
            .as_ref()
            .filter(|running| running.record.project_id == project_id)
            .map(|running| running.cancelled.cancel())
            .ok_or(NOT_RUNNING)
    }

    pub fn environment_set_up_reached(
        &mut self,
        run_id: &str,
        step: EnvironmentSetupStep,
    ) -> Result<(), CoreError> {
        let Some(running) = self
            .playbook_evaluation
            .workspaces
            .set_up
            .as_mut()
            .filter(|running| running.run_id == run_id)
        else {
            return Ok(());
        };
        running.record.step = step;
        let record = running.record.clone();
        self.store
            .keep_environment_setup(&self.write_authority, record, None)
            .map_err(store_error)
    }

    /// Turns the environment on when everything went well and nobody changed
    /// it meanwhile, and brings what waited for one forward. Whether it is on.
    pub fn finish_environment_set_up(
        &mut self,
        run_id: &str,
        end: EnvironmentSetupEnd,
    ) -> Result<bool, CoreError> {
        let pool = &mut self.playbook_evaluation.workspaces;
        let Some(running) = pool.set_up.take_if(|running| running.run_id == run_id) else {
            return Ok(false);
        };
        // Its volume, unless it is kept below, has to go.
        pool.caches.look_again();
        let (outcome, output) = match &end.result {
            _ if running.cancelled.is_cancelled() => (EnvironmentSetupState::Cancelled, None),
            Ok(_) => (EnvironmentSetupState::Succeeded, None),
            Err(Ended::Cancelled) => (EnvironmentSetupState::Cancelled, None),
            Err(Ended::Failed(_, output) | Ended::Registry(_, output)) => {
                (EnvironmentSetupState::Failed, output.clone())
            }
        };
        self.note_lease_outcome(run_id, outcome, output);
        let pool = &mut self.playbook_evaluation.workspaces;
        if let Some(container) = end.leftover {
            pool.ended_containers
                .push(EndedRunContainer::new(run_id, container));
        } else {
            self.end_evaluation_workspace_lease(run_id);
        }
        let mut record = running.record;
        let project_id = record.project_id.clone();
        if !self.project_exists(&project_id) {
            return Ok(false);
        }
        let result = match end.result {
            Ok(_) if running.cancelled.is_cancelled() => Err(Ended::Cancelled),
            Ok(_) if self.saved_run_environment(&project_id) != running.replaces.as_ref() => {
                Err(Failure::ConfigurationChanged.into())
            }
            result => result,
        };
        record.finished_at_epoch_ms =
            Some(termloop_platform::current_epoch_ms().max(record.started_at_epoch_ms));
        if let Some(tries) = &running.tries {
            self.automatic_set_up_ended(&project_id, record.step, tries, result.as_ref().err())?;
        }
        let mut made = None;
        match result {
            Ok(done) => {
                record.state = EnvironmentSetupState::Succeeded;
                record.build = done.build;
                made = Some((done.environment, done.cache));
            }
            Err(Ended::Cancelled) => record.state = EnvironmentSetupState::Cancelled,
            Err(Ended::Failed(failure, output)) => {
                record.state = EnvironmentSetupState::Failed;
                record.failure = Some(failure);
                record.output = output;
            }
            Err(Ended::Registry(need, output)) => {
                record.state = EnvironmentSetupState::Failed;
                record.failure = Some(need.failure());
                record.output = output;
            }
        }
        let is_on = made.is_some();
        self.store
            .keep_environment_setup(&self.write_authority, record, made)
            .map_err(store_error)?;
        if is_on {
            self.retry_steps_waiting_for_run_environment(&project_id);
            self.retry_waiting_fixers(|request| request.project_id == project_id);
        }
        Ok(is_on)
    }

    /// The newest setup as clients see it.
    pub(crate) fn environment_set_up_status(&self, project_id: &str) -> Option<serde_json::Value> {
        let mut shown = serde_json::json!(self.store.environment_setup(project_id)?);
        shown.as_object_mut()?.remove("projectId");
        Some(shown)
    }

    /// Those of `listed` that no Project's environment names and no setup is
    /// about to use.
    pub fn unneeded_environment_images(&self, listed: Vec<String>) -> Vec<String> {
        let running = self.playbook_evaluation.workspaces.set_up.as_ref();
        listed
            .into_iter()
            .filter(|image| {
                running.is_none_or(|running| running.image != *image)
                    && !self
                        .store
                        .project_run_environments()
                        .iter()
                        .any(|environment| environment.image == *image)
            })
            .collect()
    }
}
