//! The setup agent's part: a container it may do anything in, and a way to
//! hand over what it found out. Its word counts for nothing: the server
//! repeats a submission in a clean container, and only that decides.
//!
//! The setup's worker holds one end of the workbench and waits; the calls of
//! the agent's tools hold the other.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use termloop_domain::{
    AgentDockerRule, AgentEnvironmentSetup, AgentLaunchSelection, EnvironmentVariable,
    ProjectRunEnvironment, RunEnvironmentSource, may_not_be_public,
};
use termloop_platform::Cancellation;

mod journal;
pub use journal::SeenWorkbench;

use crate::package_registries::{PackageRegistries, RegistryNeed};
use crate::session_launch::{AgentLaunchPlan, AgentMcpRole};
use crate::{CoreError, CoreRuntime};
use termloop_teams_containers::image_build::ImagePlan;
use termloop_teams_containers::memory_gate::light::only_runs_these;
use termloop_teams_containers::{CommandUser, RunCommandOutput, RunCommandRefusal, RunContainer};

/// How long a setup by an agent may take, its submissions included.
pub(crate) const AGENT_TIME: Duration = Duration::from_secs(100 * 60);
const SUBMISSIONS_MAX: u32 = 6;
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// Commands that say nothing about a project, beside those that only read.
const PROVES_NOTHING: &[&str] = &[":", "exit", "export", "mkdir", "set", "sleep", "touch"];

/// What the agent did next.
pub(super) enum Next {
    Submitted(AgentEnvironmentSetup),
    Needs(RegistryNeed),
    Gone,
    Over,
}

/// What the server says to a submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Judged {
    Accepted,
    Refused {
        reason: String,
        output: Option<String>,
    },
}

#[derive(Default)]
struct Bench {
    builder: Option<Arc<RunContainer>>,
    submitted: Option<AgentEnvironmentSetup>,
    /// One is looked at until it is judged.
    is_judging: bool,
    judged: Option<Judged>,
    submissions: u32,
    needs: Option<RegistryNeed>,
    agent_is_gone: bool,
    is_over: bool,
    /// Its container and all repeats have a Docker.
    has_docker: bool,
}

pub struct Workbench {
    registries: PackageRegistries,
    project_id: String,
    docker: AgentDockerRule,
    bench: Mutex<Bench>,
    changed: Condvar,
}

impl Workbench {
    pub(super) fn new(
        registries: PackageRegistries,
        project_id: &str,
        docker: AgentDockerRule,
    ) -> Self {
        Self {
            docker,
            registries,
            project_id: project_id.to_owned(),
            bench: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Bench> {
        self.bench.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn opens(&self, builder: Arc<RunContainer>) {
        self.lock().builder = Some(builder);
    }

    /// Waits until the agent hands something over, is gone, or may not go on.
    pub(super) fn next(&self, cancelled: &Cancellation, ends_at: Instant) -> Next {
        let mut bench = self.lock();
        loop {
            if cancelled.is_cancelled() || Instant::now() >= ends_at {
                return Next::Over;
            }
            if let Some(submitted) = bench.submitted.take() {
                return Next::Submitted(submitted);
            }
            if let Some(needs) = bench.needs.take() {
                return Next::Needs(needs);
            }
            if bench.agent_is_gone {
                return Next::Gone;
            }
            bench = self
                .changed
                .wait_timeout(bench, LOOK_EVERY)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Answers the submission. Whether there may be another one.
    pub(super) fn judges(&self, judged: Judged) -> bool {
        let mut bench = self.lock();
        bench.is_judging = false;
        bench.judged = Some(judged);
        self.changed.notify_all();
        bench.submissions < SUBMISSIONS_MAX
    }

    /// Nothing more is taken, and nobody waits any longer.
    pub(super) fn ends(&self) {
        let mut bench = self.lock();
        bench.is_over = true;
        bench.builder = None;
        self.changed.notify_all();
    }

    pub(super) fn has_docker(&self) -> bool {
        self.lock().has_docker
    }

    /// Gives its container a Docker at once, where the server itself found
    /// what needs one. Blocking, for the seconds it takes to start.
    fn grants_docker(&self) -> Value {
        let refused = |why: &str| self.answer("refused", Some(why.into()), None);
        match self.docker {
            AgentDockerRule::Has | AgentDockerRule::MayAsk => {}
            AgentDockerRule::NotNeeded => {
                return refused(
                    "The server found nothing in the repository that needs a Docker. Leave out tests that do.",
                );
            }
            AgentDockerRule::AdminDecides | AgentDockerRule::TurnedOff => {
                return refused(
                    "An admin of this server decides that for this repository. Go on without one and leave out tests that need it.",
                );
            }
        }
        let builder = self.lock().builder.clone();
        if !builder.is_some_and(|builder| builder.start_docker()) {
            return refused(
                "A Docker could not be started on this server. Go on without one and leave out tests that need it.",
            );
        }
        self.lock().has_docker = true;
        self.answer("granted", None, None)
    }

    fn agent_left(&self) {
        self.lock().agent_is_gone = true;
        self.changed.notify_all();
    }

    /// Blocking, for as long as the command takes.
    pub fn run_command(
        &self,
        command: &str,
        timeout_seconds: Option<u32>,
        as_test: bool,
    ) -> Result<RunCommandOutput, RunCommandRefusal> {
        let builder = self
            .lock()
            .builder
            .clone()
            .ok_or(RunCommandRefusal::ContainerGone)?;
        // Its own user is root there.
        let user = if as_test {
            CommandUser::OwnWithoutProxy
        } else {
            CommandUser::Own
        };
        builder.run_command(command, timeout_seconds, user)
    }

    /// Takes what the agent hands over. Blocking, until the server repeated
    /// it. What can be seen to be wrong at once costs no submission.
    pub fn submit(&self, submission: Value) -> Value {
        if submission["needsDocker"] == true && submission.get("script").is_none() {
            return self.grants_docker();
        }
        let submission = match self.read(submission) {
            Ok(submission) => submission,
            Err(reason) => return self.answer("refused", Some(reason), None),
        };
        let mut bench = self.lock();
        let refusal = if bench.is_over || bench.needs.is_some() {
            Some("The setup is over. Stop.")
        } else if bench.is_judging {
            Some("Another submission is being tried. Wait for its answer.")
        } else if bench.submissions >= SUBMISSIONS_MAX {
            Some("No submission is left. Stop.")
        } else {
            None
        };
        if let Some(refusal) = refusal {
            drop(bench);
            return self.answer("refused", Some(refusal.into()), None);
        }
        match submission {
            Submission::Needs(needs) => {
                bench.needs = Some(needs);
                self.changed.notify_all();
                drop(bench);
                return self.answer("noted", None, None);
            }
            Submission::Setup(setup) => {
                bench.submissions += 1;
                bench.is_judging = true;
                bench.judged = None;
                bench.submitted = Some(setup);
                self.changed.notify_all();
            }
        }
        let judged = loop {
            if let Some(judged) = bench.judged.take() {
                break Some(judged);
            }
            if bench.is_over {
                break None;
            }
            bench = self
                .changed
                .wait(bench)
                .unwrap_or_else(PoisonError::into_inner);
        };
        drop(bench);
        match judged {
            Some(Judged::Accepted) => self.answer("accepted", None, None),
            Some(Judged::Refused { reason, output }) => {
                self.answer("refused", Some(reason), output)
            }
            None => self.answer("refused", Some("The setup is over. Stop.".into()), None),
        }
    }

    fn answer(&self, status: &str, reason: Option<String>, output: Option<String>) -> Value {
        let left = SUBMISSIONS_MAX.saturating_sub(self.lock().submissions);
        let mut answer = json!({ "status": status, "submissionsLeft": left });
        if let Some(reason) = reason {
            answer["reason"] = reason.into();
        }
        if let Some(output) = output {
            answer["output"] = output.into();
        }
        answer
    }
}

enum Submission {
    Setup(AgentEnvironmentSetup),
    Needs(RegistryNeed),
}

impl Workbench {
    /// Or why it is none. The shape was checked against the contract.
    fn read(&self, value: Value) -> Result<Submission, String> {
        let texts = |name: &str| -> Vec<String> {
            value[name]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|text| text.as_str().map(str::to_owned))
                .collect()
        };
        let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_owned();
        if let Some(needs) = value.get("needs") {
            let host = text(&needs["host"]).to_ascii_lowercase();
            return self
                .registries
                .wanted_by_agent(&self.project_id, &host)
                .map(Submission::Needs)
                .map_err(str::to_owned);
        }
        let setup = AgentEnvironmentSetup {
            script: value["script"].as_str().unwrap_or_default().to_owned(),
            environment: value["environment"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|variable| EnvironmentVariable {
                    name: text(&variable["name"]),
                    value: variable["value"].as_str().unwrap_or_default().to_owned(),
                })
                .collect(),
            paths: texts("paths"),
            fetch_commands: texts("fetchCommands"),
            setup_commands: texts("setupCommands"),
            check_command: text(&value["checkCommand"]),
            test_command: value
                .get("testCommand")
                .map(text)
                .filter(|command| !command.is_empty()),
            known_failures: value
                .get("knownFailures")
                .map(text)
                .filter(|failures| !failures.is_empty()),
        };
        match setup.problem().or_else(|| unusable(&setup)) {
            Some(problem) => Err(problem),
            None => Ok(Submission::Setup(setup)),
        }
    }
}

/// Beyond its form: what would prove nothing, or must not be kept.
fn unusable(setup: &AgentEnvironmentSetup) -> Option<String> {
    let checks = [
        ("checkCommand", Some(&setup.check_command)),
        ("testCommand", setup.test_command.as_ref()),
    ];
    for (name, check) in checks {
        if let Some(problem) = check.and_then(|check| proves_nothing(check)) {
            return Some(format!("{name}: {problem}"));
        }
    }
    if names_the_proxy(setup) {
        return Some(format!(
            "Leave {OLD_PROXY} out: containers reach the internet directly."
        ));
    }
    for text in texts_of(setup) {
        if may_not_be_public(text) {
            return Some(
                "It seems to hold a password, a token, or an e-mail address. Leave that out."
                    .into(),
            );
        }
    }
    None
}

fn texts_of(setup: &AgentEnvironmentSetup) -> impl Iterator<Item = &String> {
    [&setup.script, &setup.check_command]
        .into_iter()
        .chain(&setup.test_command)
        .chain(&setup.known_failures)
        .chain(&setup.fetch_commands)
        .chain(&setup.setup_commands)
        .chain(setup.environment.iter().map(|variable| &variable.value))
}

/// The host that commands of earlier setups send their downloads to. It is
/// not there where a container reaches the internet itself.
const OLD_PROXY: &str = "termloop-proxy";

pub(super) fn names_the_proxy(setup: &AgentEnvironmentSetup) -> bool {
    texts_of(setup).any(|text| text.contains(OLD_PROXY))
}

pub(crate) fn proves_nothing(check: &str) -> Option<&'static str> {
    if check
        .replace("&&", "")
        .replace("2>&1", "")
        .contains(['|', ';', '&'])
    {
        return Some("join steps with && only; |, ;, ||, and & hide a failure");
    }
    let is_empty = only_runs_these(check, PROVES_NOTHING)
        || check.split("&&").all(|part| {
            only_runs_these(part, PROVES_NOTHING)
                || part
                    .split_whitespace()
                    .any(|word| ["--version", "--help", "-version"].contains(&word))
        });
    is_empty.then_some("it has to build or test the project, not only print or read")
}

/// The image and the environment of a submission, on top of the usual tools.
pub(super) fn plan_of(setup: &AgentEnvironmentSetup, usual: &ImagePlan) -> ImagePlan {
    let mut plan = usual.clone();
    plan.environment.extend(
        setup
            .environment
            .iter()
            .map(|variable| (variable.name.clone(), variable.value.clone())),
    );
    plan.paths = setup.paths.clone();
    plan.script = (!setup.script.trim().is_empty()).then(|| setup.script.clone());
    plan
}

pub(super) fn environment_of(
    setup: &AgentEnvironmentSetup,
    image: String,
    usual: &ProjectRunEnvironment,
) -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        image,
        setup_commands: setup.setup_commands.clone(),
        cache_copy: Some(!setup.fetch_commands.is_empty()),
        warm_up_commands: Some(setup.fetch_commands.clone()),
        source: Some(RunEnvironmentSource::Agent),
        ..usual.clone()
    }
}

/// The agent of the setup under way.
pub(super) struct SetupAgent {
    pub(super) bench: Arc<Workbench>,
    /// Its Session, once it is planned.
    session: Option<(String, u64)>,
}

impl SetupAgent {
    pub(super) fn new(bench: Arc<Workbench>) -> Self {
        Self {
            bench,
            session: None,
        }
    }
}

impl CoreRuntime {
    /// The agent that works environments out: the one that also knows the
    /// container engine, for it has no shell on the server.
    pub(crate) fn environment_setup_agent(&self) -> Option<AgentLaunchSelection> {
        self.container_assistant_agent()
            .map(|(_, selection)| selection)
    }

    fn setup_agent_of(&self, run_id: &str) -> Option<&SetupAgent> {
        self.playbook_evaluation
            .workspaces
            .set_up
            .as_ref()
            .filter(|running| running.run_id() == run_id)?
            .agent
            .as_ref()
    }

    /// Plans the agent of the setup `run_id`, once: when its container is
    /// there. `None` when it has one or needs none.
    pub fn plan_environment_setup_agent(
        &mut self,
        run_id: &str,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        if self
            .setup_agent_of(run_id)
            .is_none_or(|agent| agent.session.is_some())
        {
            return Ok(None);
        }
        let project_id = self
            .playbook_evaluation
            .workspaces
            .set_up
            .as_ref()
            .map(|running| running.project_id().to_owned())
            .ok_or(CoreError::NotFound)?;
        let attempts = self.failed_setup_attempts(&project_id);
        let selection = self
            .environment_setup_agent()
            .ok_or(CoreError::AgentUnsupported)?;
        let plan = self
            .plan_environment_setup(run_id, &project_id, selection.clone(), attempts)?
            .ok_or(CoreError::AgentUnsupported)?;
        let session = plan.session_identity();
        if let Some(agent) = self
            .playbook_evaluation
            .workspaces
            .set_up
            .as_mut()
            .and_then(|running| running.agent.as_mut())
        {
            agent.session = Some(session);
        }
        self.note_environment_setup_agent(&project_id, run_id, &selection);
        self.begin_setup_agent_run(&project_id, run_id)?;
        Ok(Some(plan))
    }

    /// Its agent did not start.
    pub fn environment_setup_agent_failed(&self, run_id: &str) {
        if let Some(agent) = self.setup_agent_of(run_id) {
            agent.bench.agent_left();
        }
    }

    pub(crate) fn environment_setup_may_start(
        &self,
        run_id: &str,
        session_id: &str,
        runtime_epoch: u64,
    ) -> bool {
        self.setup_agent_of(run_id)
            .and_then(|agent| agent.session.as_ref())
            .is_some_and(|(id, epoch)| id == session_id && *epoch == runtime_epoch)
    }

    /// The run and the Session of the agent under way.
    pub(crate) fn setup_agent_session(&self) -> Option<(&str, &str)> {
        let running = self.playbook_evaluation.workspaces.set_up.as_ref()?;
        let (session_id, _) = running.agent.as_ref()?.session.as_ref()?;
        Some((running.run_id(), session_id))
    }

    pub(crate) fn sets_up_with_session(&self, session_id: &str) -> bool {
        self.playbook_evaluation
            .workspaces
            .set_up
            .as_ref()
            .and_then(|running| running.agent.as_ref()?.session.as_ref())
            .is_some_and(|(id, _)| id == session_id)
    }

    pub(crate) fn note_environment_setup_exit(&self, session_id: &str, runtime_epoch: u64) {
        let agent = self
            .playbook_evaluation
            .workspaces
            .set_up
            .as_ref()
            .and_then(|running| running.agent.as_ref());
        if let Some(agent) = agent
            && agent
                .session
                .as_ref()
                .is_some_and(|(id, epoch)| id == session_id && *epoch == runtime_epoch)
        {
            agent.bench.agent_left();
        }
    }

    /// The workbench of the caller's own setup. The token decides which.
    pub fn environment_workbench_of(&self, token: &str) -> Result<SeenWorkbench, CoreError> {
        let principal = self.mcp_authorizer.authenticate(token)?;
        let AgentMcpRole::EnvironmentSetup { run_id } = principal.role() else {
            return Err(CoreError::CapabilityDenied);
        };
        if !self.environment_setup_may_start(
            run_id,
            principal.session_id(),
            principal.runtime_epoch(),
        ) {
            return Err(CoreError::CapabilityDenied);
        }
        self.setup_agent_of(run_id)
            .map(|agent| SeenWorkbench {
                bench: agent.bench.clone(),
                journals: self.playbook_evaluation.workspaces.journals.clone(),
                run_id: run_id.clone(),
            })
            .ok_or(CoreError::CapabilityDenied)
    }
}
