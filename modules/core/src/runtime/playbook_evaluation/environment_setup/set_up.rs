//! Doing what a proposal says: the image, the dependency cache, a trial,
//! and only then, in one commit, the environment itself.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use termloop_domain::{
    AgentDockerRule, AgentEnvironmentSetup, EnvironmentBuild, EnvironmentBuildOutcome,
    EnvironmentSetup, EnvironmentSetupAgentRun, EnvironmentSetupFailure as Failure,
    EnvironmentSetupState, EnvironmentSetupStep, ProjectRunCache, ProjectRunEnvironment,
    ProvedCommands, RunCacheVolume, RunCacheWarmUp, RunCacheWarmUpOutcome, RunEnvironmentSource,
    RunNetwork,
};
use termloop_platform::Cancellation;

use super::agent::{AGENT_TIME, Judged, Next, SetupAgent, Workbench, environment_of, plan_of};
use super::configuration;
use super::{DetectedEnvironment, Proposal, image_hash};
use crate::package_registries::{PackageRegistries, RegistryNeed};
use crate::runtime::playbook_evaluation::cache_warm_up::recorded;
use crate::runtime::playbook_evaluation::run_commands::EndedRunContainer;
use crate::runtime::playbook_evaluation::workspace::engine_places::ENGINE_RESTARTING;
use crate::runtime::playbook_evaluation::workspace::{
    EvaluationCommit, EvaluationWorkspaceFailure, EvaluationWorkspaceProvider,
    EvaluationWorkspaceRequest, Lease,
};
use crate::{CoreError, CoreRuntime, store_error};
use termloop_teams_containers::cache::RunCacheMount;
use termloop_teams_containers::image_build::ImagePlan;
use termloop_teams_containers::images::ImageFailure;
use termloop_teams_containers::own_docker::OwnDocker;
use termloop_teams_containers::run_output::{condensed, without_secrets};
use termloop_teams_containers::trial::{Probe, Seen, TrialFailure, Tried};
use termloop_teams_containers::{
    ContainerRuntime, RunContainer, RunContainerFailure, RunContainerRequest,
};

mod with_docker;

const TOTAL_TIME: Duration = Duration::from_secs(60 * 60);
pub(crate) const BUILDER_COMMAND_SECONDS: u32 = 30 * 60;
/// Of what a failed command printed, for people.
const KEPT_OUTPUT_MAX_BYTES: usize = 4 * 1_024;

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
    /// What was saved when it began.
    replaces: Option<ProjectRunEnvironment>,
    /// What the automatic one tries. `None` for one an admin pressed for.
    pub(super) tries: Option<Tries>,
    /// `None` when none is asked.
    pub(super) agent: Option<SetupAgent>,
}

impl RunningSetup {
    pub(super) fn run_id(&self) -> &str {
        &self.run_id
    }

    pub(super) fn project_id(&self) -> &str {
        &self.record.project_id
    }

    pub(crate) fn note_agent_run(&mut self, run: Option<EnvironmentSetupAgentRun>) {
        self.record.agent_run = run;
    }
}

/// What is remembered once an automatic setup worked.
#[derive(Clone)]
pub(super) struct Tries {
    pub(super) source: RunEnvironmentSource,
    pub(super) dependencies: String,
    /// What an agent found out earlier, which is repeated first.
    pub(super) known: Option<AgentEnvironmentSetup>,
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
    known: Option<AgentEnvironmentSetup>,
    agent: Option<Arc<Workbench>>,
    docker: AgentDockerRule,
}

/// The commit it is made for. Every container gets the same copy of it, so
/// what worked here works in a run.
struct Checkout {
    directory: PathBuf,
    git: Option<PathBuf>,
    commit: String,
}

/// One environment to make and try.
struct Trying<'a> {
    plan: &'a ImagePlan,
    image_hash: &'a str,
    environment: &'a ProjectRunEnvironment,
    probes: &'a [Probe],
    build: Option<&'a str>,
    test: Option<&'a str>,
    /// What its cache is made in.
    volume: &'a str,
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
    /// The agent's, when one worked it out.
    agent_setup: Option<AgentEnvironmentSetup>,
    /// Whether the Docker it was tried with started. `None` without one.
    docker: Option<bool>,
    seen: Seen,
}

impl Made {
    /// What worked in it, for the agents that build and test there.
    fn proved(&self) -> Option<ProvedCommands> {
        let build = self
            .build
            .as_ref()
            .filter(|build| build.outcome == EnvironmentBuildOutcome::Succeeded)?;
        Some(ProvedCommands {
            image: self.environment.image.clone(),
            build: if self.seen.build_ran_no_test {
                configuration::without_tests(&build.command)
            } else {
                build.command.clone()
            },
            test: self
                .agent_setup
                .as_ref()
                .filter(|_| !self.seen.test_ran_no_test)
                .and_then(|setup| setup.test_command.clone()),
            configuration: configuration::built_by(&build.command).map(str::to_owned),
            foreign_runtimes: self.seen.foreign_runtimes.clone(),
        })
    }
}

pub(super) enum Ended {
    Cancelled,
    Failed(Failure, Option<String>),
    /// The packages are behind a password.
    Registry(RegistryNeed, Option<String>),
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

    /// Blocking, for up to an hour, and longer with an agent. `reached` is
    /// told of each step after the first; at `Agent` the agent has to be
    /// started.
    pub fn run(self, reached: impl Fn(EnvironmentSetupStep)) -> EnvironmentSetupEnd {
        let ends_at = Instant::now()
            + if self.agent.is_some() {
                AGENT_TIME
            } else {
                TOTAL_TIME
            };
        let mut leftover = None;
        let result = self.work(ends_at, &reached, &mut leftover);
        if let Some(bench) = &self.agent {
            bench.ends();
        }
        EnvironmentSetupEnd {
            // Whatever a step says of itself, this is why it ended.
            result: if self.cancelled.is_cancelled() {
                Err(Ended::Cancelled)
            } else if result.is_err() && Instant::now() >= ends_at {
                Err(Failure::TimedOut.into())
            } else {
                result.map_err(|ended| self.or_registry(ended))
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
        self.fetch_docker(&containers);
        self.goes_on()?;
        let workspace = self
            .provider
            .prepare(&self.request)
            .map_err(|failure| match failure {
                EvaluationWorkspaceFailure::StorageFailed => Failure::DiskLimit,
                _ => Failure::RepositoryUnreadable,
            })?;
        let workspace = Checkout {
            git: containers.noting_no_git(self.provider.git_for_a_copy(&self.request, &workspace)),
            directory: PathBuf::from(workspace.directory),
            commit: workspace.commit,
        };
        if self.known.is_none() && self.agent.is_none() {
            let trying = Trying {
                plan: &proposal.plan,
                image_hash: &proposal.image_hash,
                environment: &proposal.environment,
                probes: &proposal.recipe.probes,
                build: proposal.recipe.build.as_deref(),
                test: None,
                volume: &self.volume,
            };
            return self.make(&containers, &workspace, &trying, reached, leftover);
        }
        let known = self.known.as_ref().map(|known| {
            (
                known,
                self.repeats(&containers, &workspace, known, reached, leftover)
                    .map_err(|ended| self.or_registry(ended)),
            )
        });
        match (known, &self.agent) {
            // An agent is asked only about what is of the Project's.
            (Some((_, Err(ended))), Some(bench)) if ended.is_of_the_project() => {
                if leftover.is_some() {
                    return Err(ended);
                }
                self.with_agent((&containers, &workspace), bench, ends_at, reached, leftover)
            }
            (Some((_, result)), _) => result,
            (None, Some(bench)) => {
                self.with_agent((&containers, &workspace), bench, ends_at, reached, leftover)
            }
            (None, None) => Err(Failure::ContainerFailed.into()),
        }
    }

    /// Lets an agent work the setup out, and repeats what it submits until
    /// one works.
    fn with_agent(
        &self,
        (containers, workspace): (&Arc<ContainerRuntime>, &Checkout),
        bench: &Workbench,
        ends_at: Instant,
        reached: &impl Fn(EnvironmentSetupStep),
        leftover: &mut Option<Arc<RunContainer>>,
    ) -> Result<Made, Ended> {
        self.goes_on()?;
        let usual = &self.proposal;
        let mut request = self.builder_request(workspace, &usual.environment, RunNetwork::Internet);
        request.docker = self.docker_of_the_agent();
        let builder = containers
            .open_builder(&usual.plan, &request)
            .map_err(|failure| image_failed(failure, Failure::ContainerFailed))?;
        if let Some(need) = self.closed_registry(&builder) {
            if !builder.remove() {
                leftover.get_or_insert(builder);
            }
            return Err(Ended::Registry(need, None));
        }
        bench.opens(builder.clone());
        reached(EnvironmentSetupStep::Agent);
        let mut last = None;
        let result = loop {
            match bench.next(&self.cancelled, ends_at) {
                Next::Submitted(setup) => {
                    let tried = self
                        .repeats(containers, workspace, &setup, &|_| (), leftover)
                        .map_err(|ended| self.or_registry(ended));
                    match tried {
                        Ok(made) => {
                            bench.judges(Judged::Accepted);
                            break Ok(made);
                        }
                        Err(ended) if leftover.is_some() || !ended.is_of_the_project() => {
                            break Err(ended);
                        }
                        Err(ended) => {
                            let more = bench.judges(ended.told());
                            last = Some(ended);
                            if !more {
                                break Err(gave_up(last));
                            }
                        }
                    }
                }
                Next::Needs(need) => break Err(Ended::Registry(need, None)),
                Next::Gone => break Err(gave_up(last)),
                // `run` says which of the two it was.
                Next::Over => break Err(Failure::TimedOut.into()),
            }
        };
        bench.ends();
        if !builder.remove() {
            leftover.get_or_insert(builder);
            return result.and(Err(Failure::ContainerFailed.into()));
        }
        result
    }

    /// A registry the repository names that lets nobody in without a password,
    /// or that no container reaches: no agent gets past it. It is asked from
    /// the untouched container, which reaches public addresses only.
    fn closed_registry(&self, builder: &RunContainer) -> Option<RegistryNeed> {
        let unopened = self.registries.unopened(&self.request.project_id);
        if unopened.is_empty() {
            return None;
        }
        let asks = unopened
            .iter()
            .map(|(_, address)| {
                // An address holds no quote, see `registries::addresses`.
                format!(
                    "curl -gs -m 10 -o /dev/null -w '%{{http_code}} %{{http_connect}}\\n' '{address}'"
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        let answer = builder
            .run_unseen(&asks, None, crate::CommandUser::Own)
            .ok()?;
        answer
            .output
            .lines()
            .zip(unopened)
            .find_map(|(line, (need, _))| {
                let (answered, connected) = line.trim().split_once(' ')?;
                (answered == "401" || connected == "403").then_some(need)
            })
    }

    /// A failure as what it comes down to when a registry is behind it. A
    /// failed build does not count: a test may print the same.
    fn or_registry(&self, ended: Ended) -> Ended {
        let Ended::Failed(Failure::ImageFailed | Failure::InstallFailed, Some(output)) = &ended
        else {
            return ended;
        };
        match self
            .registries
            .refused_elsewhere(&self.request.project_id, output)
        {
            Some(need) => Ended::Registry(need, Some(output.clone())),
            None => ended,
        }
    }

    /// Does what an agent wrote, and once more without the configuration that
    /// builds for another processor, where one does: that builds here, but
    /// what it makes cannot run here. The second counts when it is better.
    fn repeats(
        &self,
        containers: &Arc<ContainerRuntime>,
        workspace: &Checkout,
        setup: &AgentEnvironmentSetup,
        reached: &impl Fn(EnvironmentSetupStep),
        leftover: &mut Option<Arc<RunContainer>>,
    ) -> Result<Made, Ended> {
        let setup = configuration::restoring_what_is_built(setup);
        let first = self.repeats_in(
            containers,
            workspace,
            (&setup, &self.volume),
            reached,
            leftover,
        )?;
        let foreign = &first.seen.foreign_runtimes;
        let Some(other) = configuration::for_this_processor(&setup, foreign) else {
            return Ok(first);
        };
        // The first one's is still needed should this not do.
        let volume = containers.cache_volume_name();
        let second = self.repeats_in(containers, workspace, (&other, &volume), reached, leftover);
        match second {
            Ok(second) if second.seen.foreign_runtimes.is_empty() => {
                if first.cache.is_some() {
                    containers.remove_cache_volume(&self.volume);
                }
                Ok(second)
            }
            second => {
                if second.is_ok_and(|second| second.cache.is_some()) {
                    containers.remove_cache_volume(&volume);
                }
                Ok(first)
            }
        }
    }

    /// Does what `setup` says, in clean containers, and tries it as a run
    /// would have it. Its cache is made in `volume`.
    fn repeats_in(
        &self,
        containers: &Arc<ContainerRuntime>,
        workspace: &Checkout,
        (setup, volume): (&AgentEnvironmentSetup, &str),
        reached: &impl Fn(EnvironmentSetupStep),
        leftover: &mut Option<Arc<RunContainer>>,
    ) -> Result<Made, Ended> {
        let usual = &self.proposal;
        let plan = plan_of(setup, &usual.plan);
        let image_hash = image_hash(containers, &plan);
        let image = containers
            .environment_image_name(&image_hash)
            .ok_or(Failure::ContainerRuntimeUnavailable)?;
        let environment = environment_of(setup, image, &usual.environment);
        let trying = Trying {
            plan: &plan,
            image_hash: &image_hash,
            environment: &environment,
            probes: &usual.recipe.probes,
            build: Some(&setup.check_command),
            test: setup.test_command.as_deref(),
            volume,
        };
        let made = self.make(containers, workspace, &trying, reached, leftover);
        if made.is_err() && environment.has_cache() && leftover.is_none() {
            // The next one fills one of the same name.
            containers.remove_cache_volume(volume);
        }
        made.map(|made| Made {
            agent_setup: Some(setup.clone()),
            ..made
        })
    }

    fn builder_request(
        &self,
        workspace: &Checkout,
        environment: &ProjectRunEnvironment,
        network: RunNetwork,
    ) -> RunContainerRequest {
        RunContainerRequest {
            run_id: self.request.run_id.clone(),
            environment: builder_environment(environment, network),
            source: workspace.directory.clone(),
            git: workspace.git.clone(),
            cache: RunCacheMount::None,
            makes_image: true,
            docker: OwnDocker::Off,
        }
    }

    /// The image, the cache, and the trial of one environment. Once more from
    /// the start when a command was killed for memory it would have now: what
    /// it left half done is gone with its container and cache.
    fn make(
        &self,
        containers: &Arc<ContainerRuntime>,
        workspace: &Checkout,
        trying: &Trying<'_>,
        reached: &impl Fn(EnvironmentSetupStep),
        leftover: &mut Option<Arc<RunContainer>>,
    ) -> Result<Made, Ended> {
        let run_id = &self.request.run_id;
        containers.take_to_try_alone(run_id);
        let made = self.make_once(containers, workspace, trying, reached, leftover);
        // Also one that was made: its build may be what was killed.
        if leftover.is_some() || !containers.take_to_try_alone(run_id) {
            return made;
        }
        self.goes_on()?;
        if trying.environment.has_cache() {
            containers.remove_cache_volume(trying.volume);
        }
        self.make_once(containers, workspace, trying, reached, leftover)
    }

    fn make_once(
        &self,
        containers: &Arc<ContainerRuntime>,
        workspace: &Checkout,
        trying: &Trying<'_>,
        reached: &impl Fn(EnvironmentSetupStep),
        leftover: &mut Option<Arc<RunContainer>>,
    ) -> Result<Made, Ended> {
        let proposal = &self.proposal;
        // The builder reaches the internet only when it fetches something.
        let network = if trying.plan.fetches() {
            RunNetwork::Internet
        } else {
            RunNetwork::None
        };
        let mut builder = self.builder_request(workspace, trying.environment, network);
        if trying.plan.script.is_none() {
            // A recipe's commands need nothing of the repository.
            builder.source = PathBuf::new();
            builder.git = None;
        }
        containers
            .make_environment_image(trying.image_hash, trying.plan, &builder)
            .map_err(|failure| image_failed(failure, Failure::ImageFailed))?;

        self.goes_on()?;
        reached(EnvironmentSetupStep::Cache);
        let mut request = RunContainerRequest {
            run_id: self.request.run_id.clone(),
            environment: trying.environment.for_warm_up(),
            source: workspace.directory.clone(),
            git: workspace.git.clone(),
            cache: RunCacheMount::Fill(trying.volume.to_owned()),
            makes_image: false,
            docker: OwnDocker::Off,
        };
        let mut cache = None;
        if trying.environment.has_cache() {
            self.goes_on()?;
            let access = self.registries.access_of(&self.request.project_id);
            containers.reach_registries(access.clone());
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
                    volume: trying.volume.to_owned(),
                    branch: proposal.branch.clone(),
                    commit: workspace.commit.clone(),
                    warmed_at_epoch_ms: finished,
                }),
                last_warm_up: RunCacheWarmUp {
                    branch: proposal.branch.clone(),
                    commit: Some(workspace.commit.clone()),
                    started_at_epoch_ms: started,
                    finished_at_epoch_ms: finished,
                    outcome: RunCacheWarmUpOutcome::Succeeded,
                    commands,
                },
            });
        }

        self.goes_on()?;
        reached(EnvironmentSetupStep::Trial);
        request.environment = trying.environment.for_commands();
        request.cache = match cache {
            Some(_) => RunCacheMount::ReadOnly(trying.volume.to_owned()),
            None => RunCacheMount::None,
        };
        request.docker = self.docker_of_a_trial();
        let trial = containers.try_out(&request, trying.probes, trying.build, trying.test);
        *leftover = trial.leftover;
        let tried = trial.result.map_err(|failure| match failure {
            TrialFailure::Container(failure) => container_failed(failure).into(),
            TrialFailure::Tool(output) => Ended::Failed(Failure::ToolFailed, kept(&output)),
            TrialFailure::Install(output) => Ended::Failed(Failure::InstallFailed, kept(&output)),
        })?;
        let seen = tried
            .as_ref()
            .map(|tried| tried.seen.clone())
            .unwrap_or_default();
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
            environment: trying.environment.clone(),
            cache,
            build,
            agent_setup: None,
            seen,
            docker: request.docker.has_place().then_some(trial.had_docker),
        })
    }

    fn goes_on(&self) -> Result<(), Ended> {
        if self.cancelled.is_cancelled() {
            return Err(Ended::Cancelled);
        }
        Ok(())
    }
}

fn builder_environment(
    environment: &ProjectRunEnvironment,
    network: RunNetwork,
) -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        setup_commands: vec![],
        network,
        command_timeout_seconds: BUILDER_COMMAND_SECONDS,
        total_seconds: termloop_domain::RUN_TOTAL_MAX_SECONDS,
        ..environment.for_warm_up()
    }
}

impl Ended {
    /// Whether another setup could do better, and not another time.
    fn is_of_the_project(&self) -> bool {
        match self {
            // An agent has no password either.
            Self::Cancelled | Self::Registry(..) => false,
            Self::Failed(failure, _) => matches!(
                failure,
                Failure::ImageFailed
                    | Failure::CacheFailed
                    | Failure::InstallFailed
                    | Failure::ToolFailed
                    | Failure::BuildFailed
                    | Failure::DiskLimit
            ),
        }
    }

    /// The same for the agent whose submission it was.
    fn told(&self) -> Judged {
        let (reason, output) = match self {
            Self::Failed(failure, output) => (
                match failure {
                    Failure::ImageFailed => "script failed in a clean container.",
                    Failure::CacheFailed => "A command of fetchCommands failed.",
                    Failure::InstallFailed => "A command of setupCommands failed.",
                    Failure::BuildFailed => {
                        "checkCommand or testCommand did not end with 0; output starts with the one."
                    }
                    Failure::DiskLimit => "It needs more disk space than a run may use.",
                    _ => "The image lost its usual tools: git does not answer.",
                },
                output,
            ),
            Self::Cancelled | Self::Registry(..) => ("The setup is over.", &None),
        };
        Judged::Refused {
            reason: reason.into(),
            output: output.clone(),
        }
    }
}

/// Whether somebody decided about the environment while one was made.
fn was_changed(
    saved: Option<&ProjectRunEnvironment>,
    replaces: Option<&ProjectRunEnvironment>,
) -> bool {
    match (saved, replaces) {
        (Some(saved), Some(replaces)) => !saved.is_same_place(replaces),
        // Only the rules for changes were set.
        (Some(saved), None) => saved.enabled || !saved.image.is_empty(),
        (None, replaces) => replaces.is_some(),
    }
}

/// Of an agent that ended without one that works, with what its last
/// submission failed with.
fn gave_up(last: Option<Ended>) -> Ended {
    match last {
        Some(Ended::Failed(_, output)) => Ended::Failed(Failure::AgentGaveUp, output),
        _ => Failure::AgentGaveUp.into(),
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

const WITHHELD: &str = "The output may hold a secret, so it is not kept.";

/// What tells why it failed in `output`, without the lines that look like they
/// hold a secret.
pub(super) fn kept(output: &str) -> Option<String> {
    let Some(text) = without_secrets(output) else {
        return Some(WITHHELD.into());
    };
    let kept = condensed(&text, KEPT_OUTPUT_MAX_BYTES);
    (!kept.is_empty()).then_some(kept)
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
            agent_run: None,
        };
        // Recorded first: a restart then finds what it ended.
        self.store
            .keep_environment_setup(&self.write_authority, record.clone(), None)
            .map_err(store_error)?;
        let docker = self.automation_of(project_id).docker.rule();
        let known = tries.as_ref().and_then(|tries| tries.known.clone());
        let agent = tries
            .as_ref()
            .filter(|tries| tries.source == RunEnvironmentSource::Agent)
            .filter(|_| self.environment_setup_agent().is_some())
            .map(|_| {
                Arc::new(Workbench::new(
                    self.package_registries.clone(),
                    project_id,
                    docker,
                ))
            });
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
            replaces: proposal.replaces.clone(),
            tries,
            agent: agent.clone().map(SetupAgent::new),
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
            known,
            agent,
            docker,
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
        // Of two caches it may have left one that it could not remove.
        pool.caches.look_again();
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
            Ok(mut made) => {
                let saved = self.saved_run_environment(&project_id);
                if was_changed(saved, running.replaces.as_ref()) {
                    Err(Failure::ConfigurationChanged.into())
                } else {
                    // What was decided about changes meanwhile stays.
                    if let Some(saved) = saved {
                        made.environment.protected_paths = saved.protected_paths.clone();
                        made.environment.fixer_attempts_max = saved.fixer_attempts_max;
                    }
                    Ok(made)
                }
            }
            result => result,
        };
        record.finished_at_epoch_ms =
            Some(termloop_platform::current_epoch_ms().max(record.started_at_epoch_ms));
        if let Some(run) = &mut record.agent_run {
            run.commands = self
                .playbook_evaluation
                .workspaces
                .journals
                .commands(run_id);
        }
        if let Some(tries) = &running.tries {
            let ended = match &result {
                Ok(made) => Ok(made.agent_setup.clone()),
                Err(ended) => Err(ended),
            };
            let agent_run_id = record.agent_run.as_ref().map(|run| run.id.clone());
            self.automatic_set_up_ended(&project_id, (record.step, agent_run_id), tries, ended)?;
        }
        self.keep_docker_of(&project_id, &result)?;
        if let Ok(made) = &result {
            self.keep_proved_commands(&project_id, made.proved())?;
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
        let shown_fields = shown.as_object_mut()?;
        shown_fields.remove("projectId");
        if let Some(run) = shown_fields.remove("agentRun") {
            shown_fields.insert("agentRunId".into(), run["id"].clone());
        }
        Some(shown)
    }

    /// Those of `listed` that no Project's environment names. None while a
    /// setup is under way: it may just have made one that nothing names yet,
    /// and its end asks again.
    pub fn unneeded_environment_images(&self, listed: Vec<String>) -> Vec<String> {
        if self.playbook_evaluation.workspaces.set_up.is_some() {
            return vec![];
        }
        listed
            .into_iter()
            .filter(|image| {
                !self
                    .store
                    .project_run_environments()
                    .iter()
                    .any(|environment| environment.image == *image)
            })
            .collect()
    }
}
