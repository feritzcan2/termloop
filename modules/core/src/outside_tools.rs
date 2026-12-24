//! The outside tools of the server's agent: which its account has, and which
//! of them an admin lets agent actions and Team agents use.
//!
//! The account is asked by starting its agent just far enough. The first
//! line it writes names every service and tool; the process is stopped at
//! that line, before it can write an answer. Nothing but names is read or
//! kept.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{
    OUTSIDE_SERVICES_MAX, OUTSIDE_TOOL_NAME_MAX_BYTES, OUTSIDE_TOOLS_MAX, PlaybookAgentAction,
    PlaybookConfiguration, PlaybookStepAction, PlaybookStepAnswer, outside_service_key,
    valid_outside_service, valid_outside_tool,
};
use termloop_platform::{PrivateCommandExit, PrivateCommandRequest, run_private_command};

use crate::runtime::outside_action::{PROVIDER, empty_directory};
use crate::{CoreError, CoreRuntime, store_error};

/// Connecting every service takes seconds; more than this is a failure.
const READING_BOUND: Duration = Duration::from_secs(45);
const READING_OUTPUT_MAX_BYTES: usize = 2 * 1024 * 1024;
const SERVICES_MAX: usize = 100;
const TOOLS_PER_SERVICE_MAX: usize = 300;
const SERVICE_NAME_MAX_CHARS: usize = 120;
/// TermLoop's own server, should an account list one by that name.
const OWN_SERVER: &str = "termloop_next";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutsideToolReadingFailure {
    AgentUnavailable,
    CouldNotStart,
    TimedOut,
    Unreadable,
}

impl OutsideToolReadingFailure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AgentUnavailable => "agentUnavailable",
            Self::CouldNotStart => "couldNotStart",
            Self::TimedOut => "timedOut",
            Self::Unreadable => "unreadable",
        }
    }
}

/// What one start of the agent said its account has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutsideToolReading {
    pub(crate) services: Vec<Service>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Service {
    pub(crate) name: String,
    status: &'static str,
    /// Sorted. Empty until it is connected.
    pub(crate) tools: Vec<String>,
    unusable: usize,
}

impl Service {
    pub(crate) fn is_connected(&self) -> bool {
        self.status == "connected"
    }
}

/// One start of the agent, planned under the core lock.
pub struct OutsideToolReadingPlan {
    launch: termloop_invocation::LaunchPayload,
    account: Option<termloop_agents::AgentAccountContext>,
    directory: std::path::PathBuf,
}

impl OutsideToolReadingPlan {
    pub fn account_name(&self) -> Option<&str> {
        self.account.as_ref().map(|account| account.name.as_str())
    }

    /// Blocking, for seconds. Never call it under the core lock.
    pub fn execute(self) -> Result<OutsideToolReading, OutsideToolReadingFailure> {
        let reading = self.read();
        let _ = termloop_platform::sweep_directory_files(&self.directory);
        reading
    }

    fn read(&self) -> Result<OutsideToolReading, OutsideToolReadingFailure> {
        let could_not_start = OutsideToolReadingFailure::CouldNotStart;
        if let Some(account) = &self.account {
            account.prepare().map_err(|_| could_not_start)?;
        }
        read_first_line(PrivateCommandRequest {
            program: self.launch.program().into(),
            args: self.launch.args().iter().map(Into::into).collect(),
            cwd: self.directory.clone(),
            environment: self.launch.environment().clone(),
            timeout: READING_BOUND,
            output_limit: READING_OUTPUT_MAX_BYTES,
            record_path: self.directory.join("reading.process"),
        })
    }
}

/// Runs the agent until its first line is there, or its time is over.
fn read_first_line(
    request: PrivateCommandRequest,
) -> Result<OutsideToolReading, OutsideToolReadingFailure> {
    let stop = Arc::new(AtomicBool::new(false));
    // The sender is gone at once, so the agent's input is closed.
    let (_, input) = mpsc::sync_channel(1);
    let mut buffer = Vec::new();
    let mut reading = None;
    let exit = run_private_command(request, input, stop.clone(), |bytes, is_error| {
        if is_error || reading.is_some() {
            return;
        }
        buffer.extend_from_slice(bytes);
        while let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
            let line = buffer.drain(..=end).collect::<Vec<_>>();
            if let Some(first) = OutsideToolReading::of_first_line(&line) {
                reading = Some(first);
                // Before it can go on to answer anything.
                stop.store(true, Ordering::Release);
                return;
            }
        }
    })
    .map_err(|_| OutsideToolReadingFailure::CouldNotStart)?;
    reading.ok_or(match exit {
        PrivateCommandExit::TimedOut => OutsideToolReadingFailure::TimedOut,
        _ => OutsideToolReadingFailure::Unreadable,
    })
}

impl OutsideToolReading {
    /// The services and tools of the agent's `system`/`init` line, `None` for
    /// any other line.
    pub(crate) fn of_first_line(line: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        struct Line {
            #[serde(rename = "type")]
            kind: String,
            subtype: String,
            tools: Vec<String>,
            mcp_servers: Vec<Server>,
        }
        #[derive(Deserialize)]
        struct Server {
            name: String,
            #[serde(default)]
            status: String,
        }
        let line = serde_json::from_slice::<Line>(line).ok()?;
        if line.kind != "system" || line.subtype != "init" {
            return None;
        }
        let services = line
            .mcp_servers
            .iter()
            .filter(|server| tool_name_part(&server.name) != OWN_SERVER)
            .take(SERVICES_MAX)
            .filter_map(|server| {
                let name = plain_line(&server.name, SERVICE_NAME_MAX_CHARS)?;
                let status = match server.status.as_str() {
                    "connected" => "connected",
                    "needs-auth" => "needsSignIn",
                    "failed" => "failed",
                    "pending" => "pending",
                    _ => "unknown",
                };
                let mut tools = Vec::new();
                let mut unusable = 0;
                // Until it is signed in, a service only offers ways to do that.
                if status == "connected" {
                    let prefix = format!("mcp__{}__", tool_name_part(&server.name));
                    for tool in line.tools.iter().filter(|tool| tool.starts_with(&prefix)) {
                        if valid_outside_tool(tool) && tools.len() < TOOLS_PER_SERVICE_MAX {
                            tools.push(tool.clone());
                        } else {
                            unusable += 1;
                        }
                    }
                    tools.sort();
                    tools.dedup();
                }
                Some(Service {
                    name,
                    status,
                    tools,
                    unusable,
                })
            })
            .collect();
        Some(Self { services })
    }

    pub fn services(&self) -> Value {
        self.services
            .iter()
            .map(|service| {
                let mut row = json!({
                    "name": service.name,
                    "status": service.status,
                    "tools": service.tools,
                });
                if service.unusable > 0 {
                    row["unusableToolCount"] = json!(service.unusable);
                }
                row
            })
            .collect()
    }
}

/// How Claude writes a service's name inside its tools' names.
fn tool_name_part(name: &str) -> String {
    let part = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '_' | '-') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if !name.starts_with("claude.ai ") {
        return part;
    }
    part.split('_')
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

fn plain_line(text: &str, max: usize) -> Option<String> {
    let line = text
        .chars()
        .filter(|character| !character.is_control())
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned();
    (!line.is_empty()).then_some(line)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Update {
    allowed: Vec<String>,
    /// Absent keeps the services as they are.
    allowed_services: Option<Vec<String>>,
    expected_revision: u64,
}

impl CoreRuntime {
    /// What an admin allowed: exact names and their revision.
    pub fn allowed_outside_tools(&self) -> Value {
        let settings = self.store.outside_tools();
        json!({ "revision": settings.revision, "allowed": settings.allowed })
    }

    /// The services an admin allowed as a whole.
    pub fn allowed_outside_services(&self) -> Value {
        json!(self.store.outside_tools().allowed_services)
    }

    /// Replaces what agent actions and deciding Team agents may use. Only an
    /// admin's own request gets here: neither the workflow assistant nor any
    /// other agent has a way.
    pub(crate) fn update_outside_tools(&mut self, params: Value) -> Result<Value, CoreError> {
        let update: Update = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("outside tools".into()))?;
        if update.allowed.len() > OUTSIDE_TOOLS_MAX {
            return Err(CoreError::InvalidParams(format!(
                "allowed: at most {OUTSIDE_TOOLS_MAX} tools can be allowed"
            )));
        }
        for (index, tool) in update.allowed.iter().enumerate() {
            if !valid_outside_tool(tool) {
                return Err(CoreError::InvalidParams(format!(
                    "allowed: \"{}\" is not the exact name of one outside tool",
                    plain_line(tool, OUTSIDE_TOOL_NAME_MAX_BYTES).unwrap_or_default()
                )));
            }
            if update.allowed[..index].contains(tool) {
                return Err(CoreError::InvalidParams(format!(
                    "allowed: \"{tool}\" is named twice"
                )));
            }
        }
        let services = update
            .allowed_services
            .unwrap_or_else(|| self.store.outside_tools().allowed_services.clone());
        if services.len() > OUTSIDE_SERVICES_MAX {
            return Err(CoreError::InvalidParams(format!(
                "allowedServices: at most {OUTSIDE_SERVICES_MAX} services can be allowed"
            )));
        }
        for (index, service) in services.iter().enumerate() {
            let key = outside_service_key(service);
            if !valid_outside_service(service)
                || services[..index]
                    .iter()
                    .any(|other| outside_service_key(other) == key)
            {
                return Err(CoreError::InvalidParams(format!(
                    "allowedServices: \"{}\" is not the plain name of one service, or is named twice",
                    plain_line(service, SERVICE_NAME_MAX_CHARS).unwrap_or_default()
                )));
            }
        }
        self.store
            .allow_outside_tools(
                &self.write_authority,
                update.allowed,
                services,
                update.expected_revision,
            )
            .map_err(store_error)?;
        self.retry_evaluations_without_outside_tools();
        Ok(self.allowed_outside_tools())
    }

    /// Asks the steps again whose agent waited for an allowed tool.
    pub(crate) fn retry_evaluations_without_outside_tools(&mut self) {
        self.retry_waiting_evaluations(|reason, _| {
            reason == crate::team_agents::OUTSIDE_TOOL_NOT_ALLOWED
        });
    }

    pub fn plan_outside_tool_reading(
        &self,
    ) -> Result<OutsideToolReadingPlan, OutsideToolReadingFailure> {
        if !self.can_run_playbook_evaluator(PROVIDER) {
            return Err(OutsideToolReadingFailure::AgentUnavailable);
        }
        let could_not_start = OutsideToolReadingFailure::CouldNotStart;
        let account = self
            .resolve_agent_account(PROVIDER, None)
            .map_err(|_| OutsideToolReadingFailure::AgentUnavailable)?;
        let directory = empty_directory(self.store.state_directory()).ok_or(could_not_start)?;
        match termloop_invocation::outside_tool_reading(
            PROVIDER,
            &directory.to_string_lossy(),
            account.as_ref(),
        ) {
            Ok(launch) => Ok(OutsideToolReadingPlan {
                launch,
                account,
                directory,
            }),
            Err(_) => {
                let _ = termloop_platform::sweep_directory_files(&directory);
                Err(could_not_start)
            }
        }
    }

    /// Refuses an agent action this server would not carry out. One that
    /// `current` has already is left alone: what became of it since is told
    /// when its turn comes, and must not block an unrelated change.
    pub(crate) fn admit_agent_actions(
        &self,
        current: Option<&PlaybookConfiguration>,
        next: &PlaybookConfiguration,
    ) -> Result<(), CoreError> {
        let known = current
            .into_iter()
            .flat_map(PlaybookConfiguration::all_milestones)
            .flat_map(|step| step.on_yes_actions.iter().chain(&step.on_no_actions))
            .collect::<Vec<_>>();
        for step in next.all_milestones() {
            let answered = [
                (PlaybookStepAnswer::Yes, &step.on_yes_actions),
                (PlaybookStepAnswer::No, &step.on_no_actions),
            ];
            for (answer, action) in answered
                .into_iter()
                .flat_map(|(answer, actions)| actions.iter().map(move |action| (answer, action)))
                .filter(|(_, action)| !known.contains(action))
            {
                let (name, problem) = match action {
                    PlaybookStepAction::Comment { .. } => continue,
                    PlaybookStepAction::Agent(agent) => {
                        (&agent.name, self.agent_action_problem(agent))
                    }
                    PlaybookStepAction::PullRequest(opens) => (
                        &opens.name,
                        self.pull_request_action_problem(step, answer, opens),
                    ),
                };
                if let Some(problem) = problem {
                    return Err(CoreError::InvalidParams(format!(
                        "action \"{name}\" of step \"{}\": {problem}",
                        step.title
                    )));
                }
            }
        }
        Ok(())
    }

    /// Why this server would not carry out `action`, in plain words.
    pub(crate) fn agent_action_problem(&self, action: &PlaybookAgentAction) -> Option<String> {
        if let Some(id) = &action.team_agent_id {
            match self
                .effective_team_agents()
                .iter()
                .find(|agent| agent.id == *id)
            {
                None => return Some(format!("this server has no Team agent \"{id}\"")),
                Some(agent) if agent.provider != PROVIDER => {
                    return Some(format!(
                        "\"{}\" runs on {}; only a Claude agent can act outside TermLoop for now",
                        agent.name, agent.provider
                    ));
                }
                Some(_) => {}
            }
        }
        self.outside_tool_not_allowed(&action.tools)
            .or_else(|| self.outside_service_not_allowed(&action.outside_services))
    }

    /// Names the first of `tools` this server does not allow.
    pub(crate) fn outside_tool_not_allowed(&self, tools: &[String]) -> Option<String> {
        self.store
            .outside_tools()
            .first_refused(tools)
            .map(|tool| {
                format!(
                    "\"{tool}\" is not allowed. An admin allows outside tools under Agents, Outside tools"
                )
            })
    }
}

/// The same answer for a connection that only reads: it sees that an agent
/// acts, which one, and with what tools, but not what it is told.
pub fn without_outside_instructions(method: &str, mut result: Value) -> Value {
    fn strip(value: &mut Value) {
        match value {
            Value::Array(values) => values.iter_mut().for_each(strip),
            Value::Object(fields) => {
                let acts = matches!(
                    fields.get("kind").and_then(Value::as_str),
                    Some("agent" | "act" | "outsideAction" | "pullRequest" | "opensPullRequest")
                );
                if acts {
                    fields.remove("instructions");
                }
                fields.values_mut().for_each(strip);
            }
            _ => {}
        }
    }
    if matches!(
        method,
        "playbook.get" | "playbookJob.list" | "workflowAssistant.get"
    ) {
        strip(&mut result);
    }
    result
}

#[cfg(test)]
mod tests;
