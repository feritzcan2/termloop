//! What the server remembers of setting a Project's run environment up by
//! itself, so that it goes on after a restart and repeats nothing that
//! already failed.

use serde::{Deserialize, Serialize};

use crate::{
    EnvironmentSetupFailure, EnvironmentSetupStep, RunEnvironmentSource,
    is_unsafe_display_character, valid_commit_oid,
};

pub const ENVIRONMENT_ATTEMPTS_MAX: usize = 12;
pub const ENVIRONMENT_REASON_MAX_BYTES: usize = 400;
pub const ENVIRONMENT_SCRIPT_MAX_BYTES: usize = 16 * 1_024;
/// As in the contract.
pub const ENVIRONMENT_KNOWN_FAILURES_MAX_BYTES: usize = 2_000;
pub const ENVIRONMENT_VARIABLES_MAX: usize = 20;
pub const ENVIRONMENT_PATHS_MAX: usize = 10;

/// One way that did not lead to an environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentAttempt {
    pub source: RunEnvironmentSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<EnvironmentSetupStep>,
    pub failure: EnvironmentSetupFailure,
    /// What the server had no recipe for, in a few words, or the host of the
    /// registry that wants a password.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The end of what the failed command printed, without what looks secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Of the agent that did not manage it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_run_id: Option<String>,
}

/// How one Project is built, as a setup agent found out and the server then
/// repeated with success. All of it runs only in containers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentEnvironmentSetup {
    /// Installs the tools, as root of the container that becomes the image.
    pub script: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub environment: Vec<EnvironmentVariable>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fetch_commands: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setup_commands: Vec<String>,
    pub check_command: String,
    /// A quick part of the tests, when `check_command` only builds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_command: Option<String>,
    /// Which tests fail here on the untouched commit and why, in the agent's
    /// words. Nothing the server checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_failures: Option<String>,
}

/// The Project's own commands that ended well in its environment, after the
/// setup commands, on a tracked branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProvedCommands {
    /// Where they ran: they say nothing about another image.
    pub image: String,
    pub build: String,
    /// `None` when no test was tried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    /// The configuration of .NET that `build` builds, when it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<String>,
    /// Runtime identifiers for another processor that `build` made something
    /// for. That does not load there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub foreign_runtimes: Vec<String>,
}

impl ProvedCommands {
    fn is_valid(&self) -> bool {
        let is_name = |name: &String| {
            (1..=64).contains(&name.len())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
        };
        crate::run_environment::valid_image_reference(&self.image)
            && [Some(&self.build), self.test.as_ref()]
                .into_iter()
                .flatten()
                .all(|command| {
                    crate::run_environment::commands_problem(
                        "command",
                        std::slice::from_ref(command),
                    )
                    .is_none()
                })
            && self.configuration.iter().all(is_name)
            && self.foreign_runtimes.len() <= 4
            && self.foreign_runtimes.iter().all(is_name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentVariable {
    pub name: String,
    pub value: String,
}

/// What TermLoop decides in a container.
const RESERVED_VARIABLES: [&str; 8] = [
    "PATH",
    "HOME",
    "CI",
    "JAVA_TOOL_OPTIONS",
    "YARN_HTTP_PROXY",
    "YARN_HTTPS_PROXY",
    "LD_PRELOAD",
    "DOCKER_HOST",
];

impl AgentEnvironmentSetup {
    /// What is wrong with it, for its agent. The variables and folders become
    /// part of the image's own text, so nothing in them can end a line or a
    /// quote there.
    pub fn problem(&self) -> Option<String> {
        if self.script.len() > ENVIRONMENT_SCRIPT_MAX_BYTES || self.script.contains('\0') {
            return Some(format!(
                "script: at most {ENVIRONMENT_SCRIPT_MAX_BYTES} bytes of text"
            ));
        }
        if self.environment.len() > ENVIRONMENT_VARIABLES_MAX {
            return Some(format!(
                "environment: at most {ENVIRONMENT_VARIABLES_MAX} variables"
            ));
        }
        for EnvironmentVariable { name, value } in &self.environment {
            let upper = name.to_ascii_uppercase();
            if name.is_empty()
                || name.len() > 64
                || name.starts_with(|first: char| first.is_ascii_digit())
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                return Some("environment: a name has letters, digits, and _ only".into());
            }
            if RESERVED_VARIABLES.contains(&upper.as_str()) || upper.ends_with("_PROXY") {
                return Some(format!("environment: {name} is set by TermLoop"));
            }
            if value.len() > 500
                || value.contains(['"', '$', '\\'])
                || value.chars().any(is_unsafe_display_character)
            {
                return Some(format!(
                    "environment: the value of {name} is one line of at most 500 bytes without \", $, and \\"
                ));
            }
        }
        if self.paths.len() > ENVIRONMENT_PATHS_MAX
            || self.paths.iter().any(|path| {
                !path.starts_with('/')
                    || path.len() > 300
                    || !path
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"/._+-".contains(&byte))
            })
        {
            return Some(format!(
                "paths: at most {ENVIRONMENT_PATHS_MAX} absolute folders with plain names"
            ));
        }
        if self.known_failures.as_ref().is_some_and(|text| {
            text.len() > ENVIRONMENT_KNOWN_FAILURES_MAX_BYTES || text.contains('\0')
        }) {
            return Some(format!(
                "knownFailures: at most {ENVIRONMENT_KNOWN_FAILURES_MAX_BYTES} bytes of text"
            ));
        }
        crate::run_environment::commands_problem("fetchCommands", &self.fetch_commands)
            .or_else(|| {
                crate::run_environment::commands_problem("setupCommands", &self.setup_commands)
            })
            .or_else(|| {
                crate::run_environment::commands_problem(
                    "checkCommand",
                    std::slice::from_ref(&self.check_command),
                )
            })
            .or_else(|| {
                crate::run_environment::commands_problem(
                    "testCommand",
                    self.test_command.as_slice(),
                )
            })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentAutomation {
    pub project_id: String,
    /// Of everything in the repository that decides the environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// Of the lockfiles its dependency cache was filled from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependencies: Option<String>,
    /// The tracked branch's commit that was tried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried_at_epoch_ms: Option<u64>,
    /// The fingerprint has its environment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub settled: bool,
    /// What is under way, or has to be tried next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<RunEnvironmentSource>,
    /// How often `next` began without an end: the server stopped meanwhile.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub begun: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<EnvironmentAttempt>,
    /// An admin gave an environment of a person's back to the server, which
    /// replaces it once it has a better one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub taken_over: bool,
    /// The last one of an agent that worked. It is repeated without an agent
    /// before another one is asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_setup: Option<AgentEnvironmentSetup>,
    /// What a run of a step missed, in words of an agent: from then on an
    /// agent sets the environment up, and is told it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wanted: Option<String>,
    /// What worked in the environment the server made last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proved: Option<ProvedCommands>,
    /// Whether its jobs get a Docker of their own.
    #[serde(default, skip_serializing_if = "crate::AgentDocker::is_default")]
    pub docker: crate::AgentDocker,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

/// One line of text a person can be shown.
pub fn valid_environment_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max && !text.chars().any(is_unsafe_display_character)
}

impl EnvironmentAutomation {
    pub fn new(project_id: &str) -> Self {
        Self {
            project_id: project_id.to_owned(),
            ..Self::default()
        }
    }

    pub fn is_valid(&self) -> bool {
        !self.project_id.trim().is_empty()
            && self
                .fingerprint
                .as_deref()
                .is_none_or(|text| valid_environment_text(text, 128))
            && self.commit.as_deref().is_none_or(valid_commit_oid)
            && self.attempts.len() <= ENVIRONMENT_ATTEMPTS_MAX
            && self.attempts.iter().all(|attempt| {
                attempt
                    .output
                    .as_ref()
                    .is_none_or(|output| crate::environment_setup::valid_output(output))
                    && attempt
                        .agent_run_id
                        .as_deref()
                        .is_none_or(|id| valid_environment_text(id, 256))
                    && attempt.detail.as_deref().is_none_or(|detail| {
                        valid_environment_text(detail, ENVIRONMENT_REASON_MAX_BYTES)
                    })
            })
            && self
                .agent_setup
                .as_ref()
                .is_none_or(|setup| setup.problem().is_none())
            && self
                .wanted
                .as_deref()
                .is_none_or(|wanted| valid_environment_text(wanted, ENVIRONMENT_REASON_MAX_BYTES))
            && self.proved.as_ref().is_none_or(ProvedCommands::is_valid)
            && self.docker.is_valid()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_an_agent_writes_can_leave_its_place_in_the_image() {
        let good = AgentEnvironmentSetup {
            script: "set -e\napt-get install -y ruby".into(),
            environment: vec![EnvironmentVariable {
                name: "BUNDLE_PATH".into(),
                value: "/home/termloop/cache/bundle".into(),
            }],
            paths: vec!["/opt/ruby-3.4/bin".into()],
            fetch_commands: vec!["bundle install".into()],
            setup_commands: vec![],
            check_command: "bundle exec rake".into(),
            test_command: None,
            known_failures: None,
        };
        assert_eq!(good.problem(), None);
        let changed = |change: &dyn Fn(&mut AgentEnvironmentSetup)| {
            let mut setup = good.clone();
            change(&mut setup);
            setup.problem().unwrap_or_default()
        };
        for (name, value) in [
            ("A", "x\" y"),
            ("A", "x\nENV B=1"),
            ("A", "$HOME"),
            ("A=1 B", "x"),
            ("PATH", "/x"),
            ("https_proxy", "http://192.0.2.1"),
            ("JAVA_TOOL_OPTIONS", "-x"),
        ] {
            let problem = changed(&|setup| {
                setup.environment[0] = EnvironmentVariable {
                    name: name.into(),
                    value: value.into(),
                };
            });
            assert!(problem.starts_with("environment: "), "{name}={value}");
        }
        for path in ["bin", "/a:/b", "/a\"", "/a b"] {
            let problem = changed(&|setup| setup.paths = vec![path.into()]);
            assert!(problem.starts_with("paths: "), "{path}");
        }
        assert!(changed(&|setup| setup.script = "x".repeat(20_000)).starts_with("script: "));
        assert!(changed(&|setup| setup.check_command.clear()).starts_with("checkCommand: "));
        assert!(
            changed(&|setup| setup.known_failures = Some("x".repeat(2_001)))
                .starts_with("knownFailures: ")
        );
        assert!(
            changed(&|setup| setup.test_command = Some(" ".into())).starts_with("testCommand: ")
        );
        assert!(
            changed(&|setup| setup.fetch_commands = vec!["a\nb".into()])
                .starts_with("fetchCommands: ")
        );
    }
}
