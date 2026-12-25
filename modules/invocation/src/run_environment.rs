//! The section that tells an unattended evaluator that it can run commands in
//! a container of its own, and how the Project's setup commands went there.

use super::*;
use serde::Serialize;

pub(super) const PLAYBOOK_EVALUATOR_RUN_ENVIRONMENT_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-evaluator-run-environment",
    version: 8,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-evaluator-run-environment.md"
    ),
};

/// Stands in its place where the Team agent may run commands but the Project
/// has no run environment.
pub(super) const PLAYBOOK_EVALUATOR_READING_ONLY_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-evaluator-reading-only",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-evaluator-reading-only.md"
    ),
};

/// All setup outputs together, as JSON text. The prompt is one command-line
/// argument, whose length the operating system bounds.
const SETUP_OUTPUT_TOTAL_MAX_BYTES: usize = 8 * 1024;
const KNOWN_FAILURES_MAX_BYTES: usize = 2 * 1024;
const SETUP_COMMAND_SHOWN_MAX_BYTES: usize = 300;

/// The container an unattended evaluator may run commands in. The limits are
/// Project configuration and TermLoop's own numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookEvaluatorRunEnvironment {
    pub network: termloop_domain::RunNetwork,
    /// Reached with an allow-list, and only with one.
    pub allowed_hosts: Vec<String>,
    pub memory_mb: u32,
    pub storage: termloop_domain::RunWorkspaceStorage,
    pub disk_mb: u32,
    pub cache: PlaybookEvaluatorRunCache,
    pub command_timeout_seconds: u32,
    pub commands_max: u32,
    pub setup: Vec<PlaybookEvaluatorSetupCommand>,
    /// Why the Project itself is not built or tested there, if it is not.
    pub unbuilt: Option<UnbuiltReason>,
    /// Tests that failed there on the tracked branch, as the setup's agent
    /// said: untrusted.
    pub known_failures: Option<String>,
    pub platform: RunPlatform,
    /// What the server saw work there.
    pub proved: Option<termloop_domain::ProvedCommands>,
    pub docker: OwnDockerContext,
}

/// What the container's processor is, and what the repository builds for
/// others.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunPlatform {
    /// As .NET calls it, such as `arm64`. `None` when nobody could say.
    pub architecture: Option<String>,
    /// Runtime identifiers that project files set and that do not match it:
    /// short plain names, checked by whoever read them.
    pub foreign_runtimes: Vec<String>,
}

type Proved = termloop_domain::ProvedCommands;

/// What of the repository is built for another processor. What a build here
/// was seen to make counts for more than what project files name.
fn platform_text(platform: &RunPlatform, proved: Option<&Proved>) -> String {
    let architecture = match &platform.architecture {
        Some(architecture) => format!("`{architecture}`."),
        None => "not known; `uname -m` says it.".into(),
    };
    let names = |runtimes: &[String]| runtimes.join("`, `");
    match proved {
        Some(proved) if !proved.foreign_runtimes.is_empty() => format!(
            "{architecture} {} makes parts of this repository for `{}`, as TermLoop saw when it tried the commands below. That builds here and does not load here: tests of those parts fail, or none of them run, for that alone, which says nothing about the change.",
            match &proved.configuration {
                Some(configuration) => format!("Building in `{configuration}`"),
                None => "The build".into(),
            },
            names(&proved.foreign_runtimes)
        ),
        _ if platform.foreign_runtimes.is_empty() => architecture,
        Some(_) => format!(
            "{architecture} Project files of this repository also name `{}`. The commands below that worked here made nothing for that; another configuration may, and what it makes then does not load here and says nothing about the change.",
            names(&platform.foreign_runtimes)
        ),
        None => format!(
            "{architecture} Project files of this repository name `{}`, at least for some configurations. What is built for that does not load here and its tests fail for that alone, which says nothing about the change. Build without it: in a configuration that does not name it, or with `-p:RuntimeIdentifier={}` on the restore, the build, and the test alike.",
            names(&platform.foreign_runtimes),
            own_runtime(platform)
        ),
    }
}

/// How the commands that worked are to be used, in step with
/// [`platform_text`].
fn proved_advice(platform: &RunPlatform, proved: Option<&Proved>) -> String {
    match proved {
        None => "Take the build and test commands from the repository.".into(),
        Some(proved) if !proved.foreign_runtimes.is_empty() => format!(
            "Use the build to see whether the code compiles. Do not keep its configuration for tests of what it makes for `{}`, which does not load here. Test such a part with `-p:RuntimeIdentifier={}` on its own restore, build, and test. When that does not work either, say that it could not be tested here, never that its tests failed. Everything else is tested with the commands above.",
            proved.foreign_runtimes.join("`, `"),
            own_runtime(platform)
        ),
        Some(_) => "Build and test with these and narrow them to what the work needs. Keep their configuration, such as Debug or Release, even where the CI of the repository uses another: packages were restored for this one. Another one first needs its own restore and a build of everything, so take it only when the work is about it.".into(),
    }
}

/// What .NET calls the container's own processor.
fn own_runtime(platform: &RunPlatform) -> String {
    let architecture = platform.architecture.as_deref();
    format!("linux-{}", architecture.unwrap_or("<processor>"))
}

/// One JSON line for each command that worked.
fn proved_text(proved: Option<&Proved>) -> String {
    let Some(proved) = proved else {
        return "none recorded".into();
    };
    [
        ("build", Some(&proved.build)),
        ("test", proved.test.as_ref()),
    ]
    .into_iter()
    .filter_map(|(step, command)| {
        Some(serde_json::json!({ "step": step, "command": command? }).to_string())
    })
    .collect::<Vec<_>>()
    .join("\n")
}

/// What an agent is told of a Docker of its own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OwnDockerContext {
    #[default]
    Off,
    /// The Project has it on, but this is about a change from outside.
    ForMembersOnly,
    /// It is on and did not start.
    Unavailable,
    Running,
}

/// How to use it, or whom to send to.
pub(super) fn own_docker_text(docker: OwnDockerContext) -> &'static str {
    match docker {
        OwnDockerContext::Running => {
            "this run has its own, empty at the start and removed with the run. `docker` and `docker compose` work, and so do tests that start containers. A published port is on `localhost`. Mount only folders below `/workspace` and `$HOME`; `--privileged` does not work. Images are downloaded each time, and containers share this run's memory and disk, so start only what you need."
        }
        OwnDockerContext::Off => {
            "none, and none can be installed. When something needs it, leave that part out and say in one plain sentence of your result that it needs Docker, which an admin can turn on in the Project's settings, \"Building and testing\", \"Docker for agents\"."
        }
        OwnDockerContext::ForMembersOnly => {
            "none in this run, because the change comes from somebody outside the repository's members. When something needs it, leave that part out and say so in one plain sentence of your result."
        }
        OwnDockerContext::Unavailable => {
            "this Project has it on, but it could not start for this run. When something needs it, leave that part out and say so in one plain sentence of your result."
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnbuiltReason {
    /// The server could not prepare an environment for it.
    NotPrepared,
    /// The repository has only documents.
    NothingToBuild,
}

pub(super) const UNBUILT_ENVIRONMENT_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.unbuilt-environment",
    version: 2,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.unbuilt-environment.md"),
};

/// The section for an agent that changes code there.
pub(super) fn unbuilt_section(
    environment: &PlaybookEvaluatorRunEnvironment,
) -> Option<(&'static PromptTemplate, Vec<(&'static str, String)>)> {
    let reason = match environment.unbuilt? {
        UnbuiltReason::NotPrepared => {
            "The server could not prepare an environment in which this repository builds."
        }
        UnbuiltReason::NothingToBuild => {
            "This repository has only documents, so there is nothing to build or test."
        }
    };
    Some((
        &UNBUILT_ENVIRONMENT_TEMPLATE,
        vec![("reason", reason.to_owned())],
    ))
}

/// The Project's dependency cache, as the run finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybookEvaluatorRunCache {
    None,
    ReadOnly,
    /// Read-only, and copied to a folder of the run's own.
    Copied,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookEvaluatorSetupCommand {
    pub command: String,
    pub outcome: PlaybookEvaluatorSetupOutcome,
    /// Written by the repository's code: untrusted.
    pub output: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybookEvaluatorSetupOutcome {
    Exited(i32),
    TimedOut,
    /// The time for setup was used up, or the container was gone.
    NotRun,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SetupLine {
    command: String,
    outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    #[serde(skip_serializing_if = "String::is_empty")]
    output_end: String,
}

type Bindings = Vec<(&'static str, String)>;

/// The section's bindings and its text.
pub(super) fn bind_run_environment(
    environment: &PlaybookEvaluatorRunEnvironment,
) -> Result<(Bindings, String), InvocationError> {
    let template = &PLAYBOOK_EVALUATOR_RUN_ENVIRONMENT_TEMPLATE;
    assistant::validate_template_asset(template)?;
    let setup = &environment.setup;
    let failed = setup
        .iter()
        .filter(|command| command.outcome != PlaybookEvaluatorSetupOutcome::Exited(0))
        .count();
    let output_max_bytes = SETUP_OUTPUT_TOTAL_MAX_BYTES / setup.len().max(1);
    let lines = setup
        .iter()
        .map(|command| {
            let (outcome, exit_code) = match command.outcome {
                PlaybookEvaluatorSetupOutcome::Exited(0) => ("succeeded", Some(0)),
                PlaybookEvaluatorSetupOutcome::Exited(code) => ("failed", Some(code)),
                PlaybookEvaluatorSetupOutcome::TimedOut => ("timedOut", None),
                PlaybookEvaluatorSetupOutcome::NotRun => ("notRun", None),
            };
            serde_json::to_string(&SetupLine {
                command: playbook_evaluation::bounded(
                    &command.command,
                    SETUP_COMMAND_SHOWN_MAX_BYTES,
                )
                .to_owned(),
                outcome,
                exit_code,
                output_end: ci_results::clean_tail(&command.output, output_max_bytes),
            })
            .expect("strings serialize")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let bindings = vec![
        (
            "storage",
            match environment.storage {
                termloop_domain::RunWorkspaceStorage::Memory => "`memory`",
                termloop_domain::RunWorkspaceStorage::Disk => "`disk`",
            }
            .to_owned(),
        ),
        ("memory_mb", environment.memory_mb.to_string()),
        ("folder_mb", (environment.memory_mb / 2).to_string()),
        ("disk_mb", environment.disk_mb.to_string()),
        (
            "cache",
            match environment.cache {
                PlaybookEvaluatorRunCache::None => "this Project has none",
                PlaybookEvaluatorRunCache::ReadOnly => "`/cache`, read-only",
                PlaybookEvaluatorRunCache::Copied => {
                    "`/cache`, read-only, and this run's own writable copy in `$HOME/cache`"
                }
            }
            .to_owned(),
        ),
        (
            "network",
            match environment.network {
                termloop_domain::RunNetwork::None => "`none`",
                termloop_domain::RunNetwork::Open => "`open`",
                termloop_domain::RunNetwork::AllowList => "`allowList`",
                termloop_domain::RunNetwork::Internet => "`internet`",
            }
            .to_owned(),
        ),
        (
            "allowed_hosts",
            match environment.allowed_hosts.as_slice() {
                [] => "none".to_owned(),
                hosts => format!("`{}`", hosts.join("`, `")),
            },
        ),
        ("docker", own_docker_text(environment.docker).to_owned()),
        (
            "architecture",
            platform_text(&environment.platform, environment.proved.as_ref()),
        ),
        (
            "command_seconds",
            environment.command_timeout_seconds.to_string(),
        ),
        ("commands_max", environment.commands_max.to_string()),
        (
            "setup_status",
            match (setup.len(), failed) {
                (0, _) => "there are none".to_owned(),
                (all, 0) => format!("all {all} succeeded"),
                (all, failed) => format!("{failed} of {all} did not succeed"),
            },
        ),
        ("setup_results", lines),
        ("proved_commands", proved_text(environment.proved.as_ref())),
        (
            "proved_advice",
            proved_advice(&environment.platform, environment.proved.as_ref()),
        ),
        (
            "known_failures",
            environment
                .known_failures
                .as_deref()
                .map(|text| ci_results::clean_tail(text, KNOWN_FAILURES_MAX_BYTES))
                .filter(|text| !text.is_empty())
                .map_or_else(
                    || "none recorded".to_owned(),
                    |text| serde_json::to_string(&text).expect("strings serialize"),
                ),
        ),
    ];
    let ordered = bindings
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect::<Vec<_>>();
    let rendered = bind_ordered(template.body(), &ordered)?;
    Ok((bindings, rendered.trim_end().to_owned()))
}
