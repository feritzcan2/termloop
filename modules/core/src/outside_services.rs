//! Services an admin allowed as a whole, by name, because their tools were
//! not known. When a run starts, its services are resolved to their exact
//! tools from the last look at the agent's account; a run never gets a
//! pattern. A service the account does not have ready is a technical error
//! that names it.

use serde_json::{Value, json};
use termloop_domain::{OUTSIDE_RUN_TOOLS_MAX, TeamAgent, outside_service_key};

use crate::companion_integrations::tracker_runtime::StewardRoutineClaim;
use crate::outside_tools::{OutsideToolReading, OutsideToolReadingFailure};
use crate::team_agents::OUTSIDE_TOOL_NOT_ALLOWED;
use crate::{CoreError, CoreRuntime};

/// The typed reason when a service the agent needs is not ready.
pub(crate) const OUTSIDE_SERVICE_NOT_CONNECTED: &str = "outsideServiceNotConnected";
/// How long an agent action trusts the last look at the account.
const READING_KEPT_MS: u64 = 10 * 60_000;
/// What the workflow assistant reads of the account's services and tools.
const ASSISTANT_SERVICES_MAX: usize = 50;
const ASSISTANT_TOOLS_MAX_BYTES: usize = 24 * 1_024;

/// The last look at the agent's account that somebody needed services from.
#[derive(Default)]
pub(crate) struct OutsideServices {
    reading: Option<OutsideToolReading>,
    read_at_epoch_ms: u64,
    /// Since when agent actions wait for a look. Only one made since then can
    /// end an action: a service may have been connected after an older one.
    wanted_since_epoch_ms: Option<u64>,
    /// The server is still to be told that they wait.
    wanted: bool,
}

/// The first service that is not ready.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MissingService(pub(crate) String);

impl MissingService {
    pub(crate) fn message(&self) -> String {
        format!(
            "{} is not connected to the server's agent account, or has more tools than one run can get.",
            self.0
        )
    }
}

impl OutsideServices {
    /// `exact` and every tool of `services`, by exact name.
    fn resolved(
        &self,
        exact: &[String],
        services: &[String],
    ) -> Result<Vec<String>, MissingService> {
        let mut tools = exact.to_vec();
        for service in services {
            let missing = || MissingService(service.clone());
            let found = self
                .reading
                .as_ref()
                .map(|reading| reading.tools_of(service))
                .unwrap_or_default();
            if found.is_empty() {
                return Err(missing());
            }
            tools.extend(found);
            tools.sort();
            tools.dedup();
            if tools.len() > OUTSIDE_RUN_TOOLS_MAX {
                return Err(missing());
            }
        }
        Ok(tools)
    }
}

impl OutsideToolReading {
    /// The exact tools of the connected service people call `service`.
    fn tools_of(&self, service: &str) -> Vec<String> {
        let key = outside_service_key(service);
        self.services
            .iter()
            .filter(|known| known.is_connected() && outside_service_key(&known.name) == key)
            .flat_map(|known| known.tools.iter().cloned())
            .collect()
    }

    /// Whether each of `services` can be resolved with this look.
    pub fn has_services(&self, services: &[String]) -> bool {
        services
            .iter()
            .all(|service| !self.tools_of(service).is_empty())
    }
}

impl CoreRuntime {
    /// Keeps a look at the account for the runs that follow, with the time it
    /// was made. One that failed knows no service.
    pub fn note_outside_services(
        &mut self,
        reading: Result<OutsideToolReading, OutsideToolReadingFailure>,
        read_at_epoch_ms: u64,
    ) {
        self.outside_services.reading = reading.ok();
        self.outside_services.read_at_epoch_ms = read_at_epoch_ms;
    }

    /// Whether an agent action waits for a look at the account. Tells it once.
    pub fn take_wanted_outside_services(&mut self) -> bool {
        std::mem::take(&mut self.outside_services.wanted)
    }

    /// The services the claimed step's agent uses as a whole. The account is
    /// looked at for them before its run is planned.
    pub fn outside_services_of_claim(&self, claim: &StewardRoutineClaim) -> Vec<String> {
        claim
            .capability
            .as_ref()
            .and_then(|capability| {
                self.assigned_team_agent_id(&capability.project_id, &claim.result)
            })
            .and_then(|id| self.team_agent(Some(id)))
            .map(|agent| agent.outside_services)
            .unwrap_or_default()
    }

    /// `agent` as its run starts: with exact tools in place of its services.
    pub(crate) fn with_resolved_services(
        &self,
        mut agent: TeamAgent,
    ) -> Result<TeamAgent, &'static str> {
        let allowed = self.store.outside_tools();
        if allowed.first_refused(&agent.outside_tools).is_some()
            || allowed
                .first_refused_service(&agent.outside_services)
                .is_some()
        {
            return Err(OUTSIDE_TOOL_NOT_ALLOWED);
        }
        if !agent.outside_services.is_empty() {
            agent.outside_tools = self
                .outside_services
                .resolved(&agent.outside_tools, &agent.outside_services)
                .map_err(|_| OUTSIDE_SERVICE_NOT_CONNECTED)?;
            agent.outside_services.clear();
        }
        Ok(agent)
    }

    /// What keeps `agent` from its outside tools now, by the name of the tool
    /// or service.
    pub(crate) fn missing_outside_access(&self, agent: &TeamAgent) -> Option<String> {
        let allowed = self.store.outside_tools();
        allowed
            .first_refused(&agent.outside_tools)
            .or_else(|| allowed.first_refused_service(&agent.outside_services))
            .map(str::to_owned)
            .or_else(|| {
                self.outside_services
                    .resolved(&agent.outside_tools, &agent.outside_services)
                    .err()
                    .map(|missing| missing.0)
            })
    }

    /// The exact tools of an agent action. `None` while the account has to be
    /// looked at first: the action keeps waiting and the server is told.
    pub(crate) fn outside_action_tools(
        &mut self,
        exact: &[String],
        services: &[String],
        now: u64,
    ) -> Option<Result<Vec<String>, MissingService>> {
        if services.is_empty() {
            return Some(Ok(exact.to_vec()));
        }
        let known = &mut self.outside_services;
        let resolved = known.resolved(exact, services);
        let conclusive = match resolved {
            Ok(_) => now < known.read_at_epoch_ms.saturating_add(READING_KEPT_MS),
            Err(_) => known
                .wanted_since_epoch_ms
                .is_some_and(|since| known.read_at_epoch_ms >= since),
        };
        if conclusive {
            return Some(resolved);
        }
        known.wanted_since_epoch_ms.get_or_insert(now);
        known.wanted = true;
        None
    }

    /// Every due agent action was looked at once: when none waits any more,
    /// the next one asks for a look of its own.
    pub(crate) fn settle_wanted_outside_services(&mut self) {
        if !self.outside_services.wanted {
            self.outside_services.wanted_since_epoch_ms = None;
        }
    }

    /// Whether every tool of a planned run is still allowed: by its exact
    /// name, or with its whole service.
    pub(crate) fn outside_run_tools_are_allowed(&self, tools: &[String]) -> bool {
        let allowed = self.store.outside_tools();
        let of_services = self
            .outside_services
            .reading
            .iter()
            .flat_map(|reading| {
                allowed
                    .allowed_services
                    .iter()
                    .flat_map(|service| reading.tools_of(service))
            })
            .collect::<std::collections::HashSet<_>>();
        tools
            .iter()
            .all(|tool| allowed.allowed.contains(tool) || of_services.contains(tool))
    }

    /// Names the first of `services` this server does not allow as a whole.
    pub(crate) fn outside_service_not_allowed(&self, services: &[String]) -> Option<String> {
        self.store
            .outside_tools()
            .first_refused_service(services)
            .map(|service| {
                format!(
                    "the service \"{service}\" is not allowed. An admin allows outside services under Agents, Outside tools"
                )
            })
    }

    /// Refuses names that a look at the account shows to be wrong: a service
    /// whose exact tools are known, or a tool no connected service has.
    pub(crate) fn unusable_outside_grant(
        &self,
        tools: &[String],
        services: &[String],
    ) -> Result<(), CoreError> {
        let Some(reading) = &self.outside_services.reading else {
            return Ok(());
        };
        if let Some(service) = services
            .iter()
            .find(|service| !reading.tools_of(service).is_empty())
        {
            return Err(CoreError::InvalidParams(format!(
                "the service \"{service}\" is connected; name the exact tools it needs from connectedServices"
            )));
        }
        if let Some(tool) = tools.iter().find(|tool| {
            !reading
                .services
                .iter()
                .any(|known| known.tools.contains(tool))
        }) {
            return Err(CoreError::InvalidParams(format!(
                "no connected service has the tool \"{tool}\"; use an exact name from connectedServices, or the plain name of a service that is not connected"
            )));
        }
        Ok(())
    }

    /// The account's services for the workflow assistant: names only, and
    /// bounded, the connected ones first. `null` when they are not known.
    pub(crate) fn connected_services_reading(&self) -> Value {
        let Some(reading) = &self.outside_services.reading else {
            return Value::Null;
        };
        let mut services = reading.services.iter().collect::<Vec<_>>();
        services.sort_by_key(|service| !service.is_connected());
        let mut left = ASSISTANT_TOOLS_MAX_BYTES;
        services
            .into_iter()
            .take(ASSISTANT_SERVICES_MAX)
            .map(|service| {
                let tools = service
                    .tools
                    .iter()
                    .take_while(|tool| {
                        let fits = tool.len() <= left;
                        left -= if fits { tool.len() } else { left };
                        fits
                    })
                    .collect::<Vec<_>>();
                let mut row = json!({ "name": service.name, "connected": service.is_connected() });
                if service.is_connected() {
                    row["tools"] = json!(tools);
                }
                let left_out = service.tools.len() - tools.len();
                if left_out > 0 {
                    row["toolsNotShown"] = json!(left_out);
                }
                row
            })
            .collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const QUERY: &str = "mcp__claude_ai_New_Logs__query";
    pub(crate) const DELETE: &str = "mcp__claude_ai_New_Logs__delete";
    pub(crate) const SEND: &str = "mcp__claude_ai_Chat__send_message";

    /// An account that has Chat, and New Logs in `status`.
    pub(crate) fn account(status: &str) -> OutsideToolReading {
        let tools = if status == "connected" {
            vec![QUERY, DELETE, SEND]
        } else {
            vec![SEND]
        };
        let line = json!({
            "type": "system", "subtype": "init", "tools": tools,
            "mcp_servers": [
                {"name": "claude.ai New Logs", "status": status},
                {"name": "claude.ai Chat", "status": "connected"},
            ],
        });
        OutsideToolReading::of_first_line(line.to_string().as_bytes()).unwrap()
    }

    #[test]
    fn a_service_resolves_to_its_exact_tools_or_is_named_as_missing() {
        let look = |status| OutsideServices {
            reading: Some(account(status)),
            ..OutsideServices::default()
        };
        let services = ["new logs".to_owned()];
        assert_eq!(
            look("connected").resolved(&[SEND.into()], &services),
            Ok(vec![SEND.into(), DELETE.into(), QUERY.into()])
        );
        let missing = Err(MissingService("new logs".into()));
        assert_eq!(look("needs-auth").resolved(&[], &services), missing);
        assert_eq!(OutsideServices::default().resolved(&[], &services), missing);
        // Only a whole name counts.
        assert!(
            look("connected")
                .resolved(&[], &["Logs".to_owned()])
                .is_err()
        );
    }
}
