//! The server's Team agents: named, instructed agents that decide the
//! Playbook steps naming them. Built-ins are compiled defaults overlaid by
//! their saved edit; a step without one behaves as the Project configures.

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{
    AgentLaunchSelection, PlaybookMilestone, PlaybookStepAction, TEAM_AGENT_INSTRUCTIONS_MAX_BYTES,
    TEAM_AGENTS_MAX, TeamAgent, TeamAgentPermission, is_built_in_team_agent,
};

use crate::{CoreError, CoreRuntime, error::display_name, store_error};

/// The typed wait reason when a step names a Team agent this server lacks.
pub(crate) const TEAM_AGENT_MISSING: &str = "teamAgentMissing";
/// The typed wait reason when the named agent's provider cannot run a check.
pub(crate) const TEAM_AGENT_UNAVAILABLE: &str = "teamAgentUnavailable";
/// The typed wait reason when the named agent has an outside tool that the
/// server's allow-list does not hold any more.
pub(crate) const OUTSIDE_TOOL_NOT_ALLOWED: &str = "outsideToolNotAllowed";

/// Read-only: the selection every unattended check runs under.
const READ_PERMISSION: &str = "plan";
const DECIDES: &str = "decides";
const FIXES: &str = "fixes";
/// Steps a refused deletion names before it only counts the rest.
const NAMED_ATTACHMENTS_MAX: usize = 5;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TeamAgentDraft {
    name: String,
    description: String,
    instructions: String,
    provider: String,
    model: Option<String>,
    reasoning: Option<String>,
    #[serde(default)]
    permission: TeamAgentPermission,
    /// Absent keeps what the agent has: a client that does not know the field
    /// must not take them away unnoticed. An empty list does.
    outside_tools: Option<Vec<String>>,
    /// The same for whole services.
    outside_services: Option<Vec<String>>,
    expected_revision: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TeamAgentDelete {
    id: String,
    expected_revision: u64,
}

/// One Playbook step that names a Team agent.
struct Attachment<'a> {
    project_id: &'a str,
    project_name: &'a str,
    pipeline_name: &'a str,
    active: bool,
    milestone: &'a PlaybookMilestone,
}

impl Attachment<'_> {
    /// A step never names one agent as its judge and its fixer. Whether it
    /// also acts once the step is answered tells only of one that is neither.
    fn role(&self, id: &str) -> &'static str {
        if self.milestone.team_agent_id.as_deref() == Some(id) {
            DECIDES
        } else if self.milestone.fixer_team_agent_id.as_deref() == Some(id) {
            FIXES
        } else {
            "acts"
        }
    }
}

impl CoreRuntime {
    /// Every Team agent as it stands: built-ins first, then added ones.
    pub(crate) fn effective_team_agents(&self) -> Vec<TeamAgent> {
        let saved = &self.store.team_agents().agents;
        let mut agents = termloop_invocation::built_in_team_agents();
        for agent in &mut agents {
            if let Some(edited) = saved.iter().find(|edited| edited.id == agent.id) {
                *agent = edited.clone();
            }
        }
        agents.extend(
            saved
                .iter()
                .filter(|agent| !is_built_in_team_agent(&agent.id))
                .cloned(),
        );
        agents
    }

    pub(crate) fn team_agent(&self, id: Option<&str>) -> Option<TeamAgent> {
        let id = id?;
        self.effective_team_agents()
            .into_iter()
            .find(|agent| agent.id == id)
    }

    fn team_agent_attachments<'a>(&'a self, id: &'a str) -> impl Iterator<Item = Attachment<'a>> {
        self.store.projects().iter().flat_map(move |project| {
            let playbook = self.store.playbook_for_project(&project.id);
            let active = playbook.into_iter().map(|playbook| {
                (
                    playbook.active_pipeline_name.as_str(),
                    true,
                    &playbook.milestones,
                )
            });
            let saved = playbook
                .into_iter()
                .flat_map(|playbook| &playbook.saved_pipelines)
                .map(|pipeline| (pipeline.name.as_str(), false, &pipeline.milestones));
            active
                .chain(saved)
                .flat_map(move |(pipeline_name, active, milestones)| {
                    milestones
                        .iter()
                        .filter(move |milestone| {
                            [&milestone.team_agent_id, &milestone.fixer_team_agent_id]
                                .into_iter()
                                .any(|named| named.as_deref() == Some(id))
                                || milestone
                                    .on_yes_actions
                                    .iter()
                                    .chain(&milestone.on_no_actions)
                                    .any(|action| {
                                        match action {
                                            PlaybookStepAction::Comment { .. } => None,
                                            PlaybookStepAction::Agent(action) => {
                                                action.team_agent_id.as_deref()
                                            }
                                            PlaybookStepAction::PullRequest(action) => {
                                                Some(action.team_agent_id.as_str())
                                            }
                                        }
                                        .is_some_and(|named| named == id)
                                    })
                        })
                        .map(move |milestone| Attachment {
                            project_id: &project.id,
                            project_name: &project.name,
                            pipeline_name,
                            active,
                            milestone,
                        })
                })
        })
    }

    fn team_agent_projection(&self, agent: &TeamAgent) -> Value {
        let mut projection = json!({
            "id": agent.id,
            "builtIn": is_built_in_team_agent(&agent.id),
            "name": agent.name,
            "description": agent.description,
            "instructions": agent.instructions,
            "provider": agent.provider,
            "model": agent.model,
            "reasoning": agent.reasoning,
            "permission": agent.permission,
            "attachments": self
                .team_agent_attachments(&agent.id)
                .map(|attachment| json!({
                    "projectId": attachment.project_id,
                    "projectName": attachment.project_name,
                    "milestoneId": attachment.milestone.id,
                    "milestoneTitle": attachment.milestone.title,
                    "pipelineName": attachment.pipeline_name,
                    "active": attachment.active,
                    "role": attachment.role(&agent.id),
                }))
                .collect::<Vec<_>>(),
        });
        if !agent.outside_tools.is_empty() {
            projection["outsideTools"] = json!(agent.outside_tools);
        }
        if !agent.outside_services.is_empty() {
            projection["outsideServices"] = json!(agent.outside_services);
        }
        projection
    }

    pub(crate) fn list_team_agents(&self) -> Value {
        json!({
            "revision": self.store.team_agents().revision,
            "agents": self
                .effective_team_agents()
                .iter()
                .map(|agent| self.team_agent_projection(agent))
                .collect::<Vec<_>>(),
        })
    }

    pub(crate) fn create_team_agent(&mut self, params: Value) -> Result<Value, CoreError> {
        let id = format!("agent-{}", termloop_platform::generate_opaque_id());
        self.save_team_agent(id, params, true)
    }

    pub(crate) fn update_team_agent(&mut self, mut params: Value) -> Result<Value, CoreError> {
        let id = params
            .as_object_mut()
            .and_then(|params| params.remove("id"))
            .and_then(|id| id.as_str().map(str::to_owned))
            .ok_or_else(|| CoreError::InvalidParams("id".into()))?;
        self.save_team_agent(id, params, false)
    }

    pub(crate) fn save_team_agent(
        &mut self,
        id: String,
        params: Value,
        create: bool,
    ) -> Result<Value, CoreError> {
        let draft: TeamAgentDraft = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("team agent".into()))?;
        let agents = self.effective_team_agents();
        if draft.expected_revision != self.store.team_agents().revision {
            return Err(CoreError::RevisionConflict);
        }
        if create && agents.len() >= TEAM_AGENTS_MAX {
            return Err(CoreError::InvalidParams(format!(
                "a server has at most {TEAM_AGENTS_MAX} agents; delete one first"
            )));
        }
        if !create && !agents.iter().any(|agent| agent.id == id) {
            return Err(CoreError::NotFound);
        }
        let expected_revision = draft.expected_revision;
        let current = agents.iter().find(|agent| agent.id == id);
        let agent = validated_team_agent(id, draft, current)?;
        if let Some(problem) = self.outside_tools_refusal(&agent, current) {
            return Err(CoreError::InvalidParams(format!("outsideTools: {problem}")));
        }
        if let Some(other) = agents
            .iter()
            .find(|other| other.id != agent.id && same_name(&other.name, &agent.name))
        {
            return Err(CoreError::InvalidParams(format!(
                "name: another agent is already named \"{}\"",
                other.name
            )));
        }
        // The two roles never mix: what decides a step cannot change it, and
        // what changes a pull request does not decide about it.
        let writes = agent.permission == TeamAgentPermission::Write;
        let refused = if writes { DECIDES } else { FIXES };
        if let Some(attachment) = self
            .team_agent_attachments(&agent.id)
            .find(|attachment| attachment.role(&agent.id) == refused)
        {
            return Err(CoreError::InvalidParams(format!(
                "permission: \"{}\" {} \"{}\" in {}. {}",
                agent.name,
                refused,
                attachment.milestone.title,
                attachment.project_name,
                if writes {
                    "An agent that writes code cannot decide a step; choose another agent for that step first"
                } else {
                    "A step's fixer needs the permission to write code; remove it from that step first"
                },
            )));
        }
        let built = self.projects_built_by(&agent.id);
        if !writes && !built.is_empty() {
            return Err(CoreError::InvalidParams(format!(
                "permission: \"{}\" builds the approved requests of {}, which needs the permission to write code; choose another agent for that first",
                agent.name,
                built.join(", ")
            )));
        }
        // Saving an agent as it already is, an untouched built-in included,
        // changes nothing.
        let revision = if agents.contains(&agent) {
            expected_revision
        } else {
            self.store
                .save_team_agent(&self.write_authority, agent.clone(), expected_revision)
                .map_err(store_error)?
        };
        Ok(json!({ "revision": revision, "agent": self.team_agent_projection(&agent) }))
    }

    pub(crate) fn delete_team_agent(&mut self, params: Value) -> Result<Value, CoreError> {
        let params: TeamAgentDelete = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("team agent".into()))?;
        let agents = self.effective_team_agents();
        let agent = agents
            .iter()
            .find(|agent| agent.id == params.id)
            .ok_or(CoreError::NotFound)?;
        if is_built_in_team_agent(&agent.id) {
            return Err(CoreError::InvalidParams(format!(
                "\"{}\" is a built-in agent: it can be edited but not deleted",
                agent.name
            )));
        }
        let used_by = self
            .team_agent_attachments(&agent.id)
            .map(|attachment| {
                format!(
                    "\"{}\" in {} ({})",
                    attachment.milestone.title, attachment.project_name, attachment.pipeline_name
                )
            })
            .collect::<Vec<_>>();
        if !used_by.is_empty() {
            let named = used_by[..used_by.len().min(NAMED_ATTACHMENTS_MAX)].join(", ");
            let more = match used_by.len().saturating_sub(NAMED_ATTACHMENTS_MAX) {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            return Err(CoreError::InvalidParams(format!(
                "\"{}\" still works on {named}{more}. Choose another agent for those Playbook steps first",
                agent.name
            )));
        }
        let built = self.projects_built_by(&agent.id);
        if !built.is_empty() {
            return Err(CoreError::InvalidParams(format!(
                "\"{}\" still builds the approved requests of {}. Choose another agent for that first",
                agent.name,
                built.join(", ")
            )));
        }
        let revision = self
            .store
            .delete_team_agent(&self.write_authority, &params.id, params.expected_revision)
            .map_err(store_error)?;
        Ok(json!({ "revision": revision }))
    }

    /// Refuses a Playbook whose step names an agent this server lacks, one
    /// whose permission does not fit its role, or the same agent twice.
    /// `steps` gives each step's title, deciding agent, and fixer.
    pub(crate) fn require_usable_team_agents<'a>(
        &self,
        steps: impl Iterator<Item = (&'a str, Option<&'a str>, Option<&'a str>)>,
    ) -> Result<(), CoreError> {
        let agents = self.effective_team_agents();
        for (title, decides, fixes) in steps {
            let permission_of = |field: &str, id: &str| {
                agents
                    .iter()
                    .find(|agent| agent.id == id)
                    .map(|agent| agent.permission)
                    .ok_or_else(|| {
                        CoreError::InvalidParams(format!(
                            "{field}: step \"{title}\" names an agent this server does not have"
                        ))
                    })
            };
            if let Some(id) = decides
                && permission_of("teamAgentId", id)? == TeamAgentPermission::Write
            {
                return Err(CoreError::InvalidParams(format!(
                    "teamAgentId: step \"{title}\" is decided by an agent that writes code. Whoever fixes a change never judges it; name it as fixerTeamAgentId instead"
                )));
            }
            if let Some(id) = fixes {
                if decides == Some(id) {
                    return Err(CoreError::InvalidParams(format!(
                        "fixerTeamAgentId: step \"{title}\" names one agent as its judge and its fixer"
                    )));
                }
                if permission_of("fixerTeamAgentId", id)? != TeamAgentPermission::Write {
                    return Err(CoreError::InvalidParams(format!(
                        "fixerTeamAgentId: step \"{title}\" names an agent without the permission to write code"
                    )));
                }
            }
        }
        Ok(())
    }

    /// The Team agent id the claimed step names, from the claim's assignment.
    /// None compares two pull requests: it may have written one of them.
    pub(crate) fn assigned_team_agent_id(
        &self,
        project_id: &str,
        assignment: &Value,
    ) -> Option<&str> {
        if crate::runtime::playbook_evaluation::change_comparison::pair_of(assignment).is_some() {
            return None;
        }
        let milestone_id = assignment["step"]["milestoneId"].as_str()?;
        self.store
            .playbook_for_project(project_id)?
            .milestones
            .iter()
            .find(|milestone| milestone.id == milestone_id)?
            .team_agent_id
            .as_deref()
    }

    /// The Team agent that decides the claimed step, with the selection it
    /// runs under. `None` when the step names none. A named agent that is
    /// missing or cannot run is a typed wait: no other agent is substituted.
    pub(crate) fn assigned_team_agent(
        &self,
        project_id: &str,
        assignment: &Value,
    ) -> Option<Result<(TeamAgent, AgentLaunchSelection), &'static str>> {
        let id = self.assigned_team_agent_id(project_id, assignment)?;
        Some(
            self.launchable_team_agent(id)
                .and_then(|(agent, selection)| {
                    Ok((self.with_resolved_services(agent)?, selection))
                }),
        )
    }

    /// Why this server does not give `agent` its outside tools. A list that
    /// `current` has already is left alone: what became of it since is told
    /// where the agent would start, and must not block an unrelated change.
    pub(crate) fn outside_tools_refusal(
        &self,
        agent: &TeamAgent,
        current: Option<&TeamAgent>,
    ) -> Option<String> {
        if current.is_some_and(|current| has_same_outside_access(current, agent)) {
            return None;
        }
        self.outside_tool_not_allowed(&agent.outside_tools)
            .or_else(|| self.outside_service_not_allowed(&agent.outside_services))
    }

    /// A Team agent with the selection it runs under, or why it cannot run.
    pub(crate) fn launchable_team_agent(
        &self,
        id: &str,
    ) -> Result<(TeamAgent, AgentLaunchSelection), &'static str> {
        let agent = self
            .effective_team_agents()
            .into_iter()
            .find(|agent| agent.id == id)
            .ok_or(TEAM_AGENT_MISSING)?;
        if !self.can_run_playbook_evaluator(&agent.provider) {
            return Err(TEAM_AGENT_UNAVAILABLE);
        }
        // The agent's own process reads only, whatever else it may do:
        // commands run in the run's container and not through the agent.
        let permission = match agent.permission {
            TeamAgentPermission::Read | TeamAgentPermission::Run | TeamAgentPermission::Write => {
                READ_PERMISSION
            }
        };
        let selection = AgentLaunchSelection::new(
            agent.model.as_deref().unwrap_or("default"),
            permission,
            agent.reasoning.as_deref().unwrap_or("default"),
        );
        Ok((agent, selection))
    }
}

pub(crate) fn has_same_outside_access(left: &TeamAgent, right: &TeamAgent) -> bool {
    left.outside_tools == right.outside_tools && left.outside_services == right.outside_services
}

fn same_name(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

fn validated_team_agent(
    id: String,
    draft: TeamAgentDraft,
    current: Option<&TeamAgent>,
) -> Result<TeamAgent, CoreError> {
    let chosen = |value: Option<String>| value.filter(|value| value != "default");
    let agent = TeamAgent {
        id,
        name: display_name("name", &draft.name)?.trim().to_owned(),
        description: display_name("description", &draft.description)?
            .trim()
            .to_owned(),
        instructions: draft.instructions.replace("\r\n", "\n").trim().to_owned(),
        provider: draft.provider,
        model: chosen(draft.model),
        reasoning: chosen(draft.reasoning),
        permission: draft.permission,
        outside_tools: draft
            .outside_tools
            .or_else(|| current.map(|agent| agent.outside_tools.clone()))
            .unwrap_or_default(),
        outside_services: draft
            .outside_services
            .or_else(|| current.map(|agent| agent.outside_services.clone()))
            .unwrap_or_default(),
    };
    if agent.instructions.is_empty() || agent.instructions.len() > TEAM_AGENT_INSTRUCTIONS_MAX_BYTES
    {
        return Err(CoreError::InvalidParams(format!(
            "instructions: write 1 to {TEAM_AGENT_INSTRUCTIONS_MAX_BYTES} bytes"
        )));
    }
    if let Some(problem) = agent.outside_tools_problem() {
        return Err(CoreError::InvalidParams(format!("outsideTools: {problem}")));
    }
    if !agent.is_valid() {
        return Err(CoreError::InvalidParams(
            "team agent: check its name, description, instructions, and provider".into(),
        ));
    }
    termloop_invocation::validate_agent_configuration(
        &agent.provider,
        agent.model.as_deref().unwrap_or("default"),
        READ_PERMISSION,
        agent.reasoning.as_deref().unwrap_or("default"),
    )
    .map_err(|error| CoreError::InvalidParams(error.to_string()))?;
    Ok(agent)
}

#[cfg(test)]
#[path = "team_agents/tests.rs"]
mod tests;
