//! Preparing the environments of a Teams server's Projects without a button.
//! Adding a Project is what allows it; the server then tries what it knows,
//! one way after the other, until one works, and says why when none does.
//!
//! What was tried is recorded before it begins, so a server that stops in the
//! middle goes on where it was, and the same failure is not repeated for the
//! same repository.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use termloop_domain::{
    AgentEnvironmentSetup, EnvironmentAttempt, EnvironmentAutomation,
    EnvironmentSetupFailure as Failure, EnvironmentSetupStep, ProjectRunEnvironment,
    ProvedCommands, RunEnvironmentSource as Source,
};

use super::docker;
use super::recipe::{Missing, MissingReason};
use super::set_up::{Ended, EnvironmentSetupPlan, Tries};
use super::{DetectedEnvironment, EnvironmentDetection, Survey};
use crate::{CoreError, CoreRuntime, required_string, store_error};
use termloop_teams_containers::PreparedRun;

const MINUTE_MS: u64 = 60 * 1_000;
/// Between two looks at a repository whose environment is as it should be.
const LOOK_EVERY_MS: u64 = 15 * MINUTE_MS;
const NO_ENGINE_EVERY_MS: u64 = MINUTE_MS;
const WAIT_EVERY_MS: u64 = 10 * MINUTE_MS;
/// What failed is tried again for a newer commit, once a day at most.
const TRY_AGAIN_AFTER_MS: u64 = 24 * 60 * MINUTE_MS;
/// A way that often begun and never ended is what stops the server.
const BEGUN_MAX: u32 = 3;
const DETAIL_MAX_BYTES: usize = termloop_domain::ENVIRONMENT_REASON_MAX_BYTES;

const ALREADY_RUNNING: &str = "alreadyRunning";
/// A person wrote the environment or turned it off.
const NOT_MANAGED: &str = "notManaged";

/// What this daemon knows beyond the saved records.
#[derive(Default)]
pub(crate) struct AutomaticSetups {
    /// Only a Teams server prepares environments by itself.
    is_on: bool,
    looks: BTreeMap<String, NextLook>,
}

impl AutomaticSetups {
    pub(super) fn is_on(&self) -> bool {
        self.is_on
    }
}

struct NextLook {
    at_epoch_ms: u64,
    waits_for: Option<Wait>,
}

/// What a setup cannot begin without. None of it is a failed attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wait {
    Docker,
    DockerUnsupported,
    TrackedBranch,
    Repository,
    Disk,
    Download,
    Server,
}

impl Wait {
    fn code(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::DockerUnsupported => "dockerUnsupported",
            Self::TrackedBranch => "trackedBranch",
            Self::Repository => "repository",
            Self::Disk => "disk",
            Self::Download => "download",
            Self::Server => "server",
        }
    }

    fn says(self) -> &'static str {
        match self {
            Self::Docker => "Docker does not answer on the server.",
            Self::DockerUnsupported => {
                "The server's container engine cannot limit what a setup reaches; Docker can."
            }
            Self::TrackedBranch => "The Project tracks no branch yet.",
            Self::Repository => "The server cannot read the repository right now.",
            Self::Disk => "Docker's disk has too little free space.",
            Self::Download => "A download of Docker's did not work.",
            Self::Server => "Another setup or other work comes first.",
        }
    }

    fn lasts_ms(self) -> u64 {
        match self {
            Self::Docker | Self::Server | Self::TrackedBranch => NO_ENGINE_EVERY_MS,
            _ => WAIT_EVERY_MS,
        }
    }

    /// What a failure stands for when it says nothing about the Project.
    fn behind(failure: Failure) -> Option<Self> {
        match failure {
            Failure::ContainerRuntimeUnavailable => Some(Self::Docker),
            Failure::NoSpace => Some(Self::Disk),
            Failure::DownloadFailed => Some(Self::Download),
            Failure::RepositoryUnreadable => Some(Self::Repository),
            _ => None,
        }
    }
}

/// What the server does for a Project now.
pub enum AutomaticStep {
    Nothing,
    SetUp(Box<EnvironmentSetupPlan>),
    /// Its lockfiles changed: the cache is filled again.
    WarmUp,
}

fn attempt(source: Source, failure: Failure) -> EnvironmentAttempt {
    EnvironmentAttempt {
        source,
        step: None,
        failure,
        detail: None,
        output: None,
        agent_run_id: None,
    }
}

/// What there is no recipe for, in one line.
fn unrecognised(missing: &[Missing]) -> Option<String> {
    let mut said = String::new();
    for missing in missing {
        let Some(tool) = missing.tool else { continue };
        let version = missing.version.as_deref().unwrap_or_default();
        let part = match &missing.found_in {
            Some(file) => format!("{tool} {version} ({file})"),
            None => format!("{tool} {version}"),
        }
        .replace("  ", " ");
        if said.len() + part.len() + 2 > DETAIL_MAX_BYTES {
            break;
        }
        if !said.is_empty() {
            said.push_str(", ");
        }
        said.push_str(part.trim());
    }
    termloop_domain::valid_environment_text(&said, DETAIL_MAX_BYTES).then_some(said)
}

/// Begins anew with what the look found.
fn begin_anew(automation: &mut EnvironmentAutomation, survey: &Survey, missing: &[Missing]) {
    let is_same = automation.fingerprint.as_ref() == Some(&survey.fingerprint);
    automation.fingerprint = Some(survey.fingerprint.clone());
    automation.settled = false;
    automation.begun = 0;
    automation.attempts.clear();
    if let Some(wanted) = &automation.wanted {
        automation.attempts.push(EnvironmentAttempt {
            detail: Some(wanted.clone()),
            ..attempt(Source::Recipe, Failure::NotRecognised)
        });
    }
    automation.next = Some(if automation.wanted.is_some() {
        // What a recipe makes is what lacked it.
        Source::Agent
    } else if is_same && automation.agent_setup.is_some() {
        // The recipe did not do for the same repository.
        Source::Agent
    } else if survey.has_nothing_to_build {
        Source::NothingToBuild
    } else if survey.is_complete {
        Source::Recipe
    } else {
        automation.attempts.push(EnvironmentAttempt {
            detail: unrecognised(missing),
            ..attempt(Source::Recipe, Failure::NotRecognised)
        });
        Source::Agent
    });
}

/// Records what did not work and turns to the next way. The usual tools are the
/// last one, and only for a Project that has nothing better.
fn goes_past(
    automation: &mut EnvironmentAutomation,
    has_environment: bool,
    failed: EnvironmentAttempt,
) {
    let next = match failed.source {
        // An agent has no password either.
        Source::Recipe if failed.failure.is_of_a_registry() => {
            (!has_environment).then_some(Source::General)
        }
        Source::Recipe => Some(Source::Agent),
        Source::Agent if !has_environment => Some(Source::General),
        _ => None,
    };
    if automation.attempts.len() >= termloop_domain::ENVIRONMENT_ATTEMPTS_MAX {
        automation.attempts.remove(0);
    }
    automation.attempts.push(failed);
    automation.next = next;
    automation.begun = 0;
}

/// The reason in words that follow "because".
fn reason_of(attempt: &EnvironmentAttempt) -> String {
    let said = match attempt.failure {
        Failure::NotRecognised => {
            return match &attempt.detail {
                Some(detail) => format!("the server has no recipe for {detail}"),
                None => "the server recognised no build files in the repository".into(),
            };
        }
        Failure::ImageFailed => "the tools could not be installed",
        Failure::RegistryPasswordNeeded | Failure::RegistryPasswordRejected => {
            return super::registry_wait::reason(attempt);
        }
        Failure::CacheFailed => "the dependencies could not be downloaded",
        Failure::InstallFailed => "the dependencies could not be installed without the network",
        Failure::ToolFailed => "an installed tool did not answer",
        Failure::BuildFailed => "the Project's own build did not work there",
        Failure::DiskLimit => "it needed more disk space than a job may use",
        Failure::TimedOut => "it took too long",
        Failure::AgentUnavailable => "no agent that could work it out is available",
        Failure::AgentGaveUp => "an agent could not work out a setup that builds",
        Failure::Interrupted => "the server stopped several times during the setup",
        _ => "the container for it could not be used",
    };
    said.into()
}

impl CoreRuntime {
    /// From here on the server prepares environments by itself.
    pub fn prepare_environments_automatically(&mut self) {
        self.playbook_evaluation.workspaces.automatic.is_on = true;
    }

    fn waits_for(&self, project_id: &str) -> Option<Wait> {
        self.playbook_evaluation
            .workspaces
            .automatic
            .looks
            .get(project_id)
            .and_then(|look| look.waits_for)
    }

    /// Whether the server prepares and renews this Project's environment. One
    /// a person wrote or turned off is that person's.
    fn prepares_environment_of(&self, project_id: &str) -> bool {
        self.store
            .environment_automation(project_id)
            .is_some_and(|automation| automation.taken_over)
            || self.saved_run_environment(project_id).is_none_or(|saved| {
                if saved.enabled {
                    saved.source.is_some()
                } else {
                    saved.source.is_none() && saved.image.is_empty()
                }
            })
    }

    pub(super) fn automation_of(&self, project_id: &str) -> EnvironmentAutomation {
        self.store
            .environment_automation(project_id)
            .cloned()
            .unwrap_or_else(|| EnvironmentAutomation::new(project_id))
    }

    /// What an agent is told of its run's container, with the tests that the
    /// setup's agent saw fail there.
    pub(crate) fn told_run_environment(
        &self,
        project_id: &str,
        run: &PreparedRun,
    ) -> termloop_invocation::PlaybookEvaluatorRunEnvironment {
        let mut told = run.container.evaluator_context(&run.setup);
        told.platform = run.platform.clone();
        let environment = run.container.environment();
        // Those of another image say nothing about this one.
        told.proved = self
            .store
            .environment_automation(project_id)
            .and_then(|automation| automation.proved.as_ref())
            .filter(|proved| environment.source.is_some() && proved.image == environment.image)
            .cloned();
        if environment.source == Some(Source::Agent) {
            told.known_failures = self
                .store
                .environment_automation(project_id)
                .and_then(|automation| automation.agent_setup.as_ref())
                .and_then(|setup| setup.known_failures.clone());
        }
        told
    }

    pub(in crate::runtime::playbook_evaluation) fn keep_proved_commands(
        &mut self,
        project_id: &str,
        proved: Option<ProvedCommands>,
    ) -> Result<(), CoreError> {
        let mut automation = self.automation_of(project_id);
        if automation.proved == proved {
            return Ok(());
        }
        automation.proved = proved;
        self.keep_automation(automation)
    }

    pub(super) fn keep_automation(
        &mut self,
        automation: EnvironmentAutomation,
    ) -> Result<(), CoreError> {
        self.store
            .keep_environment_automation(&self.write_authority, automation)
            .map_err(store_error)
    }

    /// A person changed it, whoever had it before.
    pub(crate) fn leave_environment_to_people(
        &mut self,
        project_id: &str,
    ) -> Result<(), CoreError> {
        let mut automation = self.automation_of(project_id);
        if !automation.taken_over {
            return Ok(());
        }
        automation.taken_over = false;
        self.keep_automation(automation)
    }

    pub(super) fn look_later(&mut self, project_id: &str, after_ms: u64, waits_for: Option<Wait>) {
        self.playbook_evaluation.workspaces.automatic.looks.insert(
            project_id.to_owned(),
            NextLook {
                at_epoch_ms: termloop_platform::current_epoch_ms().saturating_add(after_ms),
                waits_for,
            },
        );
    }

    /// The Project that is looked at next, when one is due. There is one
    /// setup at a time, so there is one look at a time.
    pub fn due_environment_look(
        &mut self,
        now_epoch_ms: u64,
    ) -> Option<(String, EnvironmentDetection)> {
        if self.playbook_evaluation.workspaces.set_up.is_some() {
            return None;
        }
        let mut projects = self
            .store
            .projects()
            .iter()
            .map(|project| project.id.clone())
            .collect::<Vec<_>>();
        let looks = &mut self.playbook_evaluation.workspaces.automatic.looks;
        looks.retain(|id, _| projects.contains(id));
        let due_at = |id: &String| looks.get(id).map_or(0, |look| look.at_epoch_ms);
        projects.retain(|id| due_at(id) <= now_epoch_ms);
        projects.sort_by_key(due_at);
        let project_id = projects
            .into_iter()
            .find(|id| self.prepares_environment_of(id))?;
        // Until the look is back, however it ends.
        let waits_for = self.waits_for(&project_id);
        self.look_later(&project_id, WAIT_EVERY_MS, waits_for);
        let detection = self.environment_detection(project_id.clone()).ok()?;
        Some((project_id, detection))
    }

    /// Decides what follows from a look. Whatever it begins is recorded.
    pub fn begin_automatic_set_up(
        &mut self,
        project_id: &str,
        mut detected: DetectedEnvironment,
    ) -> Result<AutomaticStep, CoreError> {
        if !self.project_exists(project_id) || !self.prepares_environment_of(project_id) {
            return Ok(AutomaticStep::Nothing);
        }
        self.note_named_registries(project_id, detected.registries.take());
        let Some(mut survey) = detected.survey.take() else {
            let wait = match detected.missing.first().map(|missing| missing.reason) {
                Some(MissingReason::ContainerRuntimeUnavailable) => Wait::Docker,
                Some(MissingReason::ContainerEngineUnsupported) => Wait::DockerUnsupported,
                Some(MissingReason::NoTrackedBranch) => Wait::TrackedBranch,
                _ => Wait::Repository,
            };
            self.look_later(project_id, wait.lasts_ms(), Some(wait));
            return Ok(AutomaticStep::Nothing);
        };
        let now = termloop_platform::current_epoch_ms();
        let mut automation = self.automation_of(project_id);
        let had = automation.docker.clone();
        automation
            .docker
            .saw(survey.docker_need.take(), survey.is_private);
        if automation.docker != had {
            self.keep_automation(automation.clone())?;
        }
        // An agent's that needs a proxy which is not there any more. It is
        // worked out anew; the present one stays until that worked.
        let is_for_proxy = automation.settled
            && automation
                .agent_setup
                .take_if(|setup| super::agent::names_the_proxy(setup))
                .is_some();
        let is_new = is_for_proxy || automation.fingerprint.as_ref() != Some(&survey.fingerprint);
        let saved = self.saved_run_environment(project_id);
        let is_gone = survey.lost_image || saved.is_none_or(|saved| !saved.enabled);
        let is_older_failure = !automation.settled
            && automation.next.is_none()
            && automation.commit.as_ref() != Some(&survey.commit)
            && automation
                .tried_at_epoch_ms
                .is_none_or(|at| now.saturating_sub(at) >= TRY_AGAIN_AFTER_MS);
        let has_agent = self.environment_setup_agent().is_some();
        let gets_an_agent = has_agent
            && !automation.settled
            && automation.next.is_none()
            && automation
                .attempts
                .iter()
                .any(|attempt| attempt.failure == Failure::AgentUnavailable);
        // It is ready, but was made without the Docker its tests may need.
        let is_for_docker = automation.settled && docker::is_worth_a_setup(&automation, has_agent);
        // An agent's from before the server looked at what a build makes. It is
        // repeated as it is; the present one stays until that worked.
        let is_unproved = automation.settled
            && !is_gone
            && automation.proved.is_none()
            && automation.agent_setup.is_some()
            && saved.is_some_and(|saved| saved.source == Some(Source::Agent));
        if is_unproved {
            automation.fingerprint = Some(survey.fingerprint.clone());
            automation.settled = false;
            automation.begun = 0;
            automation.attempts.clear();
            automation.next = Some(Source::Agent);
        } else if is_new || is_older_failure || is_for_docker || (is_gone && automation.settled) {
            begin_anew(&mut automation, &survey, &detected.missing);
        } else if gets_an_agent {
            automation
                .attempts
                .retain(|attempt| attempt.failure != Failure::AgentUnavailable);
            automation.next = Some(Source::Agent);
        } else if survey.lost_image
            && automation.next.is_none()
            && !automation
                .attempts
                .iter()
                .any(|attempt| attempt.source == Source::General)
        {
            // What failed fails again for the same repository, and beginning
            // with it anew at every look would never come to an end.
            automation.next = Some(Source::General);
        } else if automation.settled {
            return self.refresh_dependencies(project_id, automation, &survey);
        }
        let has_environment = !is_gone;
        automation.commit = Some(survey.commit.clone());
        let recipe_built_nothing = automation.attempts.iter().any(|attempt| {
            attempt.source == Source::Recipe && attempt.failure == Failure::BuildFailed
        });
        loop {
            let Some(source) = automation.next else {
                self.look_later(project_id, LOOK_EVERY_MS, None);
                self.keep_automation(automation)?;
                return Ok(AutomaticStep::Nothing);
            };
            if automation.begun >= BEGUN_MAX {
                goes_past(
                    &mut automation,
                    has_environment,
                    attempt(source, Failure::Interrupted),
                );
                continue;
            }
            let proposal = match source {
                Source::Recipe => detected.proposal.take(),
                Source::Agent if has_agent || automation.agent_setup.is_some() => {
                    survey.general.take().map(|mut proposal| {
                        proposal.environment.source = Some(source);
                        proposal
                    })
                }
                Source::Agent => {
                    goes_past(
                        &mut automation,
                        has_environment,
                        attempt(source, Failure::AgentUnavailable),
                    );
                    continue;
                }
                // Its tools and dependencies are there, only its build failed:
                // more than the usual tools.
                Source::General if recipe_built_nothing && detected.proposal.is_some() => {
                    detected.proposal.take().map(|mut proposal| {
                        proposal.recipe.build = None;
                        proposal.environment.source = Some(Source::General);
                        proposal
                    })
                }
                Source::General | Source::NothingToBuild => survey.general.take(),
            };
            let Some(proposal) = proposal else {
                goes_past(
                    &mut automation,
                    has_environment,
                    attempt(source, Failure::NotRecognised),
                );
                continue;
            };
            let tries = Tries {
                source,
                dependencies: survey.dependencies.clone(),
                known: automation
                    .agent_setup
                    .clone()
                    .filter(|_| source == Source::Agent)
                    // What was found out without a Docker does not say
                    // whether one is needed. An agent looks again.
                    .filter(|_| {
                        is_unproved || !(has_agent && docker::may_ask_for_one(&automation.docker))
                    }),
            };
            // Before it begins: a server that stops in it knows that it did.
            let mut begun = automation.clone();
            begun.begun += 1;
            begun.tried_at_epoch_ms = Some(now);
            self.keep_automation(begun)?;
            return match self.start_environment_set_up(project_id, proposal, Some(tries))? {
                Ok(plan) => {
                    self.look_later(project_id, 0, None);
                    Ok(AutomaticStep::SetUp(Box::new(plan)))
                }
                Err(refusal) => {
                    let wait = match refusal {
                        "notEnoughDisk" => Wait::Disk,
                        "notPossible" => Wait::Docker,
                        _ => Wait::Server,
                    };
                    self.look_later(project_id, wait.lasts_ms(), Some(wait));
                    self.keep_automation(automation)?;
                    Ok(AutomaticStep::Nothing)
                }
            };
        }
    }

    /// Fills the cache again when the lockfiles are others than those it was
    /// filled from. One that fails is not repeated for the same files.
    fn refresh_dependencies(
        &mut self,
        project_id: &str,
        mut automation: EnvironmentAutomation,
        survey: &Survey,
    ) -> Result<AutomaticStep, CoreError> {
        self.look_later(project_id, LOOK_EVERY_MS, None);
        if automation.dependencies.as_ref() == Some(&survey.dependencies)
            || !self
                .saved_run_environment(project_id)
                .is_some_and(ProjectRunEnvironment::has_cache)
        {
            return Ok(AutomaticStep::Nothing);
        }
        automation.dependencies = Some(survey.dependencies.clone());
        self.keep_automation(automation)?;
        Ok(AutomaticStep::WarmUp)
    }

    /// Takes the end of an automatic setup, before the environment is on.
    pub(super) fn automatic_set_up_ended(
        &mut self,
        project_id: &str,
        (step, agent_run_id): (EnvironmentSetupStep, Option<String>),
        tries: &Tries,
        ended: Result<Option<AgentEnvironmentSetup>, &Ended>,
    ) -> Result<(), CoreError> {
        let mut automation = self.automation_of(project_id);
        let has_environment = self
            .saved_run_environment(project_id)
            .is_some_and(|saved| saved.enabled);
        let begun = std::mem::take(&mut automation.begun);
        match ended {
            Ok(agent_setup) => {
                // Its own source says so from here on.
                automation.taken_over = false;
                if agent_setup.is_some() {
                    automation.agent_setup = agent_setup;
                }
                automation.settled = tries.source != Source::General;
                automation.dependencies = Some(tries.dependencies.clone());
                automation.next = None;
                self.look_later(project_id, LOOK_EVERY_MS, None);
            }
            // An admin does not want this one; agents still get a place.
            Err(Ended::Cancelled) => {
                automation.next =
                    (tries.source.is_tried() && !has_environment).then_some(Source::General);
                self.look_later(project_id, 0, None);
            }
            Err(Ended::Failed(Failure::ConfigurationChanged, _)) => {
                self.look_later(project_id, 0, None);
            }
            Err(Ended::Registry(need, output)) => {
                let failed = EnvironmentAttempt {
                    step: Some(step),
                    detail: Some(need.host.to_string()),
                    output: output.clone(),
                    agent_run_id,
                    ..attempt(tries.source, need.failure())
                };
                goes_past(&mut automation, has_environment, failed);
                self.look_later(project_id, 0, None);
            }
            Err(Ended::Failed(failure, output)) => match Wait::behind(*failure) {
                Some(wait) => {
                    if step == EnvironmentSetupStep::Agent {
                        // Its work is lost, so this is not without a limit.
                        automation.begun = begun;
                    }
                    self.look_later(project_id, wait.lasts_ms(), Some(wait));
                }
                None => {
                    let failed = EnvironmentAttempt {
                        step: Some(step),
                        output: output.clone(),
                        agent_run_id,
                        ..attempt(tries.source, *failure)
                    };
                    goes_past(&mut automation, has_environment, failed);
                    self.look_later(project_id, 0, None);
                }
            },
        }
        self.keep_automation(automation)
    }

    /// What failed so far, for an agent.
    pub(super) fn failed_setup_attempts(&self, project_id: &str) -> Vec<EnvironmentAttempt> {
        self.automation_of(project_id).attempts
    }

    /// `project.runEnvironmentRetry`: everything is tried anew. With `takeOver`
    /// also for a Project whose environment a person decided about.
    pub fn retry_environment(&mut self, params: &Value) -> Result<Value, CoreError> {
        let project_id = required_string(params, "projectId")?;
        if !self.project_exists(&project_id) {
            return Err(CoreError::NotFound);
        }
        let is_managed = self.prepares_environment_of(&project_id);
        let refusal = if self.environment_set_up_refusal(&project_id) == Some(ALREADY_RUNNING) {
            Some(ALREADY_RUNNING)
        } else if !is_managed && params["takeOver"] != true {
            Some(NOT_MANAGED)
        } else {
            None
        };
        if let Some(refusal) = refusal {
            return Ok(json!({ "accepted": false, "refusal": refusal }));
        }
        let mut automation = self.automation_of(&project_id);
        automation.fingerprint = None;
        automation.settled = false;
        automation.next = None;
        automation.begun = 0;
        automation.agent_setup = None;
        automation.wanted = None;
        automation.taken_over |= !is_managed;
        self.keep_automation(automation)?;
        self.look_later(&project_id, 0, None);
        Ok(json!({ "accepted": true }))
    }

    /// Has the environment set up anew by an agent that is told what a run of a
    /// step missed. `false` where a person decided about the environment.
    pub(crate) fn set_up_environment_with(&mut self, project_id: &str, wanted: &str) -> bool {
        let wanted = termloop_domain::one_line(
            &format!("A step of the workflow also needs: {wanted}"),
            DETAIL_MAX_BYTES,
        );
        let is_on = self.playbook_evaluation.workspaces.automatic.is_on;
        if !is_on || self.environment_setup_agent().is_none() {
            return false;
        }
        let accepted = self
            .retry_environment(&json!({ "projectId": project_id }))
            .is_ok_and(|answer| answer["accepted"] == true);
        let mut automation = self.automation_of(project_id);
        automation.wanted = Some(wanted);
        accepted && self.keep_automation(automation).is_ok()
    }

    /// Whether another environment is on its way.
    pub(crate) fn environment_is_being_made(&self, project_id: &str) -> bool {
        let automation = self.automation_of(project_id);
        let looks = self.playbook_evaluation.workspaces.automatic.is_on
            && self.prepares_environment_of(project_id);
        self.sets_up_environment(project_id)
            || (looks
                && !automation.settled
                && (automation.next.is_some() || automation.fingerprint.is_none()))
    }

    /// How far the server is with this Project, for people. `None` where it
    /// prepares nothing by itself.
    pub(crate) fn environment_automation_status(&self, project_id: &str) -> Option<Value> {
        if !self.playbook_evaluation.workspaces.automatic.is_on {
            return None;
        }
        let automation = self.automation_of(project_id);
        let saved = self
            .saved_run_environment(project_id)
            .filter(|saved| saved.enabled);
        let is_running = self.sets_up_environment(project_id);
        let is_managed = self.prepares_environment_of(project_id);
        let waits_for = self.waits_for(project_id).filter(|_| is_managed);
        let because = automation
            .attempts
            .last()
            .map(|last| {
                // That there was no agent says less than why one was needed.
                let earlier = automation.attempts.iter().rev();
                earlier
                    .clone()
                    .find(|attempt| attempt.failure != Failure::AgentUnavailable)
                    .unwrap_or(last)
            })
            .map(reason_of);
        let source = saved.and_then(|saved| saved.source);
        let (state, mut explanation) = match (saved, source) {
            (Some(_), None) if is_managed => (
                "manual",
                match &because {
                    Some(reason) if automation.next.is_none() && !is_running => format!(
                        "The server could not prepare an environment of its own, because {reason}. The one a person set up stays in use."
                    ),
                    _ => "The server prepares an environment of its own. The one a person set up stays in use until then.".into(),
                },
            ),
            (Some(_), None) => (
                "manual",
                "A person set this environment up, so the server leaves it as it is.".to_owned(),
            ),
            (Some(_), Some(Source::Recipe | Source::Agent)) => (
                "ready",
                match &because {
                    Some(reason) if !automation.settled && automation.next.is_none() => format!(
                        "Agents build and test in the environment from before the repository changed; a new one could not be made because {reason}."
                    ),
                    _ => "Agents build and test this Project on the server.".into(),
                },
            ),
            (Some(_), Some(Source::NothingToBuild)) => (
                "nothingToBuild",
                "The repository has only documents, so there is nothing to build or test.".into(),
            ),
            (Some(_), Some(Source::General)) => (
                "general",
                format!(
                    "Agents can change code here but not build or test it, because {}.",
                    because
                        .as_deref()
                        .unwrap_or("its environment is not worked out yet")
                ),
            ),
            (None, _) if is_running => (
                "settingUp",
                "The server is preparing the environment.".into(),
            ),
            (None, _) if !is_managed => ("off", "An admin turned the environment off.".into()),
            (None, _) if waits_for.is_some() => ("waiting", String::new()),
            (None, _) if automation.next.is_some() || automation.fingerprint.is_none() => (
                "queued",
                "The server prepares the environment as soon as it is this Project's turn.".into(),
            ),
            (None, _) => (
                "failed",
                format!(
                    "The server could not prepare an environment, because {}.",
                    because.as_deref().unwrap_or("the setup was called off")
                ),
            ),
        };
        if let Some(wait) = waits_for {
            explanation = format!("{explanation} {}", wait.says()).trim().to_owned();
        }
        let mut status = json!({
            "state": state,
            "explanation": explanation,
            "attempts": automation.attempts,
            "canRetry": is_managed && !is_running,
        });
        if !is_managed && !is_running {
            status["canTakeOver"] = json!(true);
        }
        if let Some(source) = source {
            status["level"] = json!(source);
        }
        if let Some(wait) = waits_for {
            status["waitingFor"] = json!(wait.code());
        }
        self.add_registry_wait(project_id, &mut status);
        Some(status)
    }
}
