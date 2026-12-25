//! What the assistant may propose, and how it is checked and applied. The
//! draft an agent writes is completed into the whole change, which is what an
//! admin sees and what is applied; both go through the commands every other
//! client uses, so a proposal can do nothing those would refuse.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use termloop_domain::{
    CONFIGURATION_VERSION_ALSO_CHANGED_MAX, ImproverSessionTarget, ImproverSessionTargetKind,
    PLAYBOOK_MILESTONES_MAX, PLAYBOOK_RETRY_DELAY_MAX_SECONDS, PLAYBOOK_RETRY_DELAY_MIN_SECONDS,
    PLAYBOOK_TITLE_MAX_BYTES, PlaybookAgentReportPolicy, PlaybookChangePath, PlaybookDecisionActor,
    PlaybookDeterministicCheck, PlaybookDeterministicCheckKind, PlaybookGateKind, PlaybookNoExit,
    PlaybookStepFixerJob, PlaybookYesExit, RoutineActionHandling, TRACKER_PROMPT_MAX_BYTES,
    TeamAgent, TeamAgentPermission, WORKFLOW_PROPOSAL_MAX_BYTES, WorkflowAssistantAuthor,
    WorkflowProposal, WorkflowProposalBase, WorkflowProposalState,
};
use termloop_store::AttributedApplication;

use crate::companion_integrations::playbook::{
    PlaybookMilestoneDraft, PlaybookWhileWaitingDraft, present_value,
};
use crate::companion_integrations::playbook_jobs::{Job, JobKind};
use crate::configuration_version::naming_actions;
use crate::runtime::step_trials::StepWayDraft;
use crate::{CoreError, CoreRuntime, store_error};

mod actions;
mod grants;
mod request_flow;
use actions::{ActionDraft, completed_actions};
use grants::{Grants, tools_and_services};
use request_flow::{ProposedRequestFlow, RequestFlowDraft};

const NEW_STEP_RETRY_DELAY_SECONDS: u64 = 600;
const NEW_WORKFLOW_NAME: &str = "Pull requests";
const ALSO_CHANGED_MAX_BYTES: usize = 500;
/// The part of the conversation an agent reads.
const READ_MESSAGES_MAX: usize = 24;
const READ_MESSAGES_MAX_BYTES: usize = 32 * 1_024;
/// All Team agents' and Jobs' instructions it reads together.
const READ_INSTRUCTIONS_MAX_BYTES: usize = 64 * 1_024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AnswerDraft {
    pub(super) reply: String,
    #[serde(default)]
    pub(super) proposal: Option<ProposalDraft>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ProposalDraft {
    pub(super) title: String,
    #[serde(default)]
    workflow: Option<WorkflowDraft>,
    #[serde(default)]
    jobs: Vec<Job>,
    #[serde(default)]
    removed_job_ids: Vec<String>,
    #[serde(default)]
    team_agents: Vec<TeamAgentDraft>,
    #[serde(default)]
    request_flow: Option<RequestFlowDraft>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorkflowDraft {
    #[serde(default)]
    name: Option<String>,
    #[serde(default, deserialize_with = "present_value")]
    max_step_entries: Option<Option<u32>>,
    #[serde(default, deserialize_with = "present_value")]
    change_path: Option<Option<PlaybookChangePath>>,
    #[serde(default)]
    independent_lines: Option<bool>,
    steps: Vec<StepDraft>,
}

/// For a step the workflow has, only what is given changes.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StepDraft {
    id: String,
    title: Option<String>,
    #[serde(default, deserialize_with = "present_value")]
    check_id: Option<Option<String>>,
    complete_when: Option<String>,
    #[serde(default, deserialize_with = "present_value")]
    deterministic_check: Option<Option<PlaybookDeterministicCheck>>,
    #[serde(default, deserialize_with = "present_value")]
    team_agent_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_value")]
    fixer_team_agent_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_value")]
    fixer_job: Option<Option<FixerJobDraft>>,
    #[serde(default, deserialize_with = "present_value")]
    on_yes: Option<Option<PlaybookYesExit>>,
    #[serde(default, deserialize_with = "present_value")]
    on_no: Option<Option<PlaybookNoExit>>,
    on_yes_actions: Option<Vec<ActionDraft>>,
    on_no_actions: Option<Vec<ActionDraft>>,
    retry_delay_seconds: Option<u64>,
    keep_watching: Option<bool>,
    ways: Option<Vec<StepWayDraft>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FixerJobDraft {
    job_id: Option<String>,
    name: Option<String>,
    instructions: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TeamAgentDraft {
    id: String,
    name: Option<String>,
    description: Option<String>,
    instructions: Option<String>,
    provider: Option<String>,
    #[serde(default, deserialize_with = "present_value")]
    model: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_value")]
    reasoning: Option<Option<String>>,
    permission: Option<TeamAgentPermission>,
    /// Exact names, and services that are not connected by their plain name.
    outside_tools: Option<Vec<String>>,
}

/// The complete change: stored with the proposal, shown, and applied.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProposalContent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workflow: Option<ProposedWorkflow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    jobs: Vec<Job>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed_job_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    team_agents: Vec<TeamAgent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_flow: Option<ProposedRequestFlow>,
    /// What Apply allows; see `grants.rs`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    outside_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    outside_services: Vec<String>,
}

impl ProposalContent {
    fn grants(&self) -> Grants {
        Grants {
            outside_tools: self.outside_tools.clone(),
            outside_services: self.outside_services.clone(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProposedWorkflow {
    name: String,
    max_step_entries: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    change_path: Option<PlaybookChangePath>,
    /// Absent in proposals kept before lines existed, and for one chain.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    independent_lines: bool,
    steps: Vec<PlaybookMilestoneDraft>,
}

/// An error in words: for the agent that has to correct it, and for the admin.
pub(super) fn reason(error: &CoreError) -> String {
    match error {
        CoreError::InvalidParams(problem) if problem == "playbook" => {
            "the workflow is not valid as a whole; check its titles, questions, and branches".into()
        }
        CoreError::InvalidParams(problem) => problem.clone(),
        other => other.to_string(),
    }
}

fn unique<'a>(what: &str, ids: impl Iterator<Item = &'a str>) -> Result<(), String> {
    let mut seen = HashSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err(format!("{what}: \"{id}\" appears twice"));
        }
    }
    Ok(())
}

impl CoreRuntime {
    pub(super) fn workflow_revisions(&self, project_id: &str) -> WorkflowProposalBase {
        WorkflowProposalBase {
            playbook_revision: self
                .store
                .playbook_for_project(project_id)
                .map_or(0, |playbook| playbook.revision),
            jobs_revision: self.playbook_jobs_revision(project_id),
            team_agents_revision: self.store.team_agents().revision,
            request_flow_revision: self
                .store
                .request_flow(project_id)
                .map_or(0, |flow| flow.revision),
        }
    }

    /// Completes a draft and proves that it can be applied, by applying it
    /// and taking that back. Returns the content to keep.
    pub(super) fn checked_proposal(
        &mut self,
        project_id: &str,
        draft: ProposalDraft,
    ) -> Result<String, String> {
        if draft.title.trim().is_empty() {
            return Err("title: name the change in one short line".into());
        }
        let mut content = self.completed(project_id, draft)?;
        if content.workflow.is_none()
            && content.jobs.is_empty()
            && content.removed_job_ids.is_empty()
            && content.team_agents.is_empty()
            && content.request_flow.is_none()
        {
            return Err(
                "the proposal changes nothing; answer without one, or propose what is missing"
                    .into(),
            );
        }
        let grants = self.grants_of(project_id, &content);
        self.unusable_outside_grant(&grants.outside_tools, &grants.outside_services)
            .map_err(|error| reason(&error))?;
        content.outside_tools = grants.outside_tools;
        content.outside_services = grants.outside_services;
        let transaction = self
            .store
            .begin_transaction(&self.write_authority)
            .map_err(|error| error.to_string())?;
        self.workflow_assistant.trying = true;
        let tried = self.write_proposal_content(project_id, &content, 1);
        self.workflow_assistant.trying = false;
        self.store
            .roll_back_transaction(&self.write_authority, transaction);
        tried.map_err(|error| reason(&error))?;
        let content = serde_json::to_string(&content).map_err(|error| error.to_string())?;
        if content.len() > WORKFLOW_PROPOSAL_MAX_BYTES {
            return Err("the proposal is too large; change less at once".into());
        }
        Ok(content)
    }

    fn completed(&self, project_id: &str, draft: ProposalDraft) -> Result<ProposalContent, String> {
        unique("jobs", draft.jobs.iter().map(|job| job.id.as_str()))?;
        unique(
            "teamAgents",
            draft.team_agents.iter().map(|agent| agent.id.as_str()),
        )?;
        unique(
            "removedJobIds",
            draft.removed_job_ids.iter().map(String::as_str),
        )?;
        if let Some(job) = draft
            .jobs
            .iter()
            .find(|job| draft.removed_job_ids.contains(&job.id))
        {
            return Err(format!("Job \"{}\" is both changed and removed", job.name));
        }
        let agents = self.effective_team_agents();
        let team_agents = draft
            .team_agents
            .into_iter()
            .map(|draft| completed_agent(&agents, draft))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|agent| !agents.contains(agent))
            .collect::<Vec<_>>();
        let request_flow = draft
            .request_flow
            .and_then(|draft| self.proposed_request_flow(project_id, draft, &team_agents, &agents));
        let known = self.playbook_jobs(project_id);
        let jobs = draft
            .jobs
            .into_iter()
            .map(|job| Job {
                built_in: false,
                ..job
            })
            .filter(|job| !known.contains(job))
            .collect::<Vec<_>>();
        // A step may use a Job the same proposal adds or changes.
        let available = jobs
            .iter()
            .chain(
                known
                    .iter()
                    .filter(|known| !jobs.iter().any(|job| job.id == known.id)),
            )
            .cloned()
            .collect::<Vec<_>>();
        let workflow = draft
            .workflow
            .map(|draft| self.completed_workflow(project_id, draft, &available))
            .transpose()?
            .flatten();
        Ok(ProposalContent {
            workflow,
            jobs,
            removed_job_ids: draft.removed_job_ids,
            team_agents,
            request_flow,
            ..ProposalContent::default()
        })
    }

    /// The whole workflow after the change, or `None` when it stays the same.
    fn completed_workflow(
        &self,
        project_id: &str,
        draft: WorkflowDraft,
        jobs: &[Job],
    ) -> Result<Option<ProposedWorkflow>, String> {
        if draft.steps.is_empty() {
            return Err("steps: a workflow keeps at least one step".into());
        }
        if draft.steps.len() > PLAYBOOK_MILESTONES_MAX {
            return Err(format!(
                "steps: a workflow has at most {PLAYBOOK_MILESTONES_MAX} steps"
            ));
        }
        unique("steps", draft.steps.iter().map(|step| step.id.as_str()))?;
        let current = self.current_workflow(project_id)?;
        let name = match (&current, draft.name) {
            // Tasks stand in a workflow by its name; another one would send
            // every pull request back to the start.
            (Some(current), Some(name)) if name != current.name => {
                return Err(format!(
                    "name: the workflow keeps its name \"{}\"; leave name out",
                    current.name
                ));
            }
            (Some(current), _) => current.name.clone(),
            (None, name) => name.unwrap_or_else(|| NEW_WORKFLOW_NAME.into()),
        };
        let max_step_entries = draft.max_step_entries.unwrap_or_else(|| {
            current
                .as_ref()
                .and_then(|current| current.max_step_entries)
        });
        let change_path = self.completed_change_path(
            project_id,
            current.as_ref().and_then(|current| current.change_path),
            draft.change_path,
        )?;
        let independent_lines = draft.independent_lines.unwrap_or_else(|| {
            current
                .as_ref()
                .is_some_and(|current| current.independent_lines)
        });
        let steps = draft
            .steps
            .into_iter()
            .map(|step| {
                let existing = current
                    .as_ref()
                    .and_then(|current| current.steps.iter().find(|known| known.id == step.id));
                completed_step(existing, step, jobs)
            })
            .collect::<Result<Vec<_>, _>>()?;
        for (index, step) in steps.iter().enumerate() {
            if let Some(rewind) = &step.rewind
                && !steps[..index]
                    .iter()
                    .any(|earlier| earlier.id == rewind.to_milestone_id)
            {
                return Err(format!(
                    "step \"{}\" sends pull requests back to step \"{}\", which must stay before it",
                    step.title, rewind.to_milestone_id
                ));
            }
        }
        let proposed = ProposedWorkflow {
            name,
            max_step_entries,
            change_path,
            independent_lines,
            steps,
        };
        let unchanged = current.is_some_and(|current| json!(current) == json!(proposed));
        Ok((!unchanged).then_some(proposed))
    }

    /// The path after the change. A path between branches needs two of them;
    /// one that is only kept is never questioned.
    fn completed_change_path(
        &self,
        project_id: &str,
        current: Option<PlaybookChangePath>,
        draft: Option<Option<PlaybookChangePath>>,
    ) -> Result<Option<PlaybookChangePath>, String> {
        let path = draft.unwrap_or(current);
        let tracked = self
            .store
            .task_source_configurations()
            .iter()
            .filter(|source| source.project_id == project_id)
            .map(|source| source.tracked_branches.len())
            .max()
            .unwrap_or(0);
        if path != current
            && matches!(
                path,
                Some(
                    PlaybookChangePath::ReleasePullRequest
                        | PlaybookChangePath::PullRequestPerChange
                        | PlaybookChangePath::DirectMerge
                )
            )
            && tracked < 2
        {
            return Err(
                "changePath: this Project tracks fewer than two branches, so a change has no next branch; a person adds one in the Project's settings first"
                    .into(),
            );
        }
        Ok(path)
    }

    fn current_workflow(&self, project_id: &str) -> Result<Option<ProposedWorkflow>, String> {
        let mut value = self
            .playbook_value(project_id)
            .map_err(|error| error.to_string())?;
        if value.is_null() {
            return Ok(None);
        }
        let steps = step_drafts(value["milestones"].take());
        Ok(Some(ProposedWorkflow {
            name: value["activePipelineName"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            max_step_entries: value["maxStepEntries"]
                .as_u64()
                .and_then(|max| u32::try_from(max).ok()),
            change_path: serde_json::from_value(value["changePath"].take())
                .map_err(|error| error.to_string())?,
            independent_lines: value["independentLines"] == true,
            steps: serde_json::from_value(steps).map_err(|error| error.to_string())?,
        }))
    }

    /// Writes a complete change for good and names it in the history. Runs
    /// inside the caller's store transaction.
    pub(super) fn apply_proposal_content(
        &mut self,
        project_id: &str,
        proposal: &WorkflowProposal,
        actor: PlaybookDecisionActor,
        now: u64,
    ) -> Result<(), CoreError> {
        let content = content_of(proposal)?;
        let also_changed = self.also_changed(project_id, &content);
        self.store
            .keep_active_playbook_version(&self.write_authority, project_id)
            .map_err(store_error)?;
        let previous = self
            .store
            .active_configuration_version(
                project_id,
                &ImproverSessionTarget {
                    target_kind: ImproverSessionTargetKind::Playbook,
                    target_id: None,
                },
            )
            .map(|version| version.id.clone());
        self.write_proposal_content(project_id, &content, now)?;
        self.store
            .attribute_playbook_version(
                &self.write_authority,
                project_id,
                previous.as_deref(),
                AttributedApplication {
                    applied_by: actor,
                    summary: super::one_line(&proposal.request, 400),
                    also_changed,
                    applied_at_epoch_ms: now,
                },
            )
            .map_err(store_error)
    }

    /// What it needs is allowed first. Agents next, so that Jobs and steps can name new ones, then Jobs.
    fn write_proposal_content(
        &mut self,
        project_id: &str,
        content: &ProposalContent,
        now: u64,
    ) -> Result<(), CoreError> {
        self.allow_grants(&content.grants())?;
        let build = content
            .request_flow
            .as_ref()
            .map(ProposedRequestFlow::build);
        // What an agent no longer does must not hold up its change.
        if let Some(None) = &build {
            self.set_request_flow_build(project_id, None)?;
        }
        for agent in &content.team_agents {
            let create = !self
                .effective_team_agents()
                .iter()
                .any(|known| known.id == agent.id);
            let mut params = json!(agent);
            if let Some(params) = params.as_object_mut() {
                params.remove("id");
                // An empty list is left out of a stored agent, but here it says
                // that the agent has none.
                params.insert("outsideTools".into(), json!(agent.outside_tools));
                params.insert("outsideServices".into(), json!(agent.outside_services));
                params.insert(
                    "expectedRevision".into(),
                    json!(self.store.team_agents().revision),
                );
            }
            self.save_team_agent(agent.id.clone(), params, create)
                .map_err(|error| {
                    CoreError::InvalidParams(format!(
                        "Team agent \"{}\": {}",
                        agent.name,
                        reason(&error)
                    ))
                })?;
        }
        if let Some(Some(build)) = build {
            self.set_request_flow_build(project_id, Some(build))?;
        }
        if !content.jobs.is_empty() || !content.removed_job_ids.is_empty() {
            self.change_playbook_jobs(project_id, &content.jobs, &content.removed_job_ids)?;
        }
        let Some(workflow) = &content.workflow else {
            return Ok(());
        };
        let current = self.playbook_value(project_id)?;
        let mut saved = current["savedPipelines"].clone();
        for pipeline in saved.as_array_mut().into_iter().flatten() {
            pipeline["milestones"] = step_drafts(pipeline["milestones"].take());
        }
        self.update_playbook(
            json!({
                "projectId": project_id,
                "activePipelineName": workflow.name,
                "milestones": workflow.steps,
                "savedPipelines": if saved.is_null() { json!([]) } else { saved },
                "maxStepEntries": workflow.max_step_entries,
                "changePath": workflow.change_path,
                "independentLines": workflow.independent_lines,
                "expectedPlaybookRevision": current["revision"].as_u64().unwrap_or(0),
                "expectedRevision": self.store.revision(),
            }),
            (0..workflow.steps.len())
                .map(|_| termloop_platform::generate_opaque_id())
                .collect(),
            now,
        )
        .map(|_| ())
    }

    /// What a change touches beside the workflow, for its version. A restore
    /// of that version leaves these as they are.
    fn also_changed(&self, project_id: &str, content: &ProposalContent) -> Vec<String> {
        let agents = self.effective_team_agents();
        let jobs = self.playbook_jobs(project_id);
        let done = |known: bool| if known { "changed" } else { "added" };
        content
            .team_agents
            .iter()
            .map(|agent| {
                let known = agents.iter().any(|known| known.id == agent.id);
                format!("Team agent {} {}", agent.name, done(known))
            })
            .chain(content.jobs.iter().map(|job| {
                let known = jobs.iter().any(|known| known.id == job.id);
                format!("Job {} {}", job.name, done(known))
            }))
            .chain(content.removed_job_ids.iter().map(|id| {
                let name = jobs
                    .iter()
                    .find(|job| job.id == *id)
                    .map_or(id.as_str(), |job| job.name.as_str());
                format!("Job {name} removed")
            }))
            .chain(content.request_flow.iter().map(ProposedRequestFlow::line))
            .chain(content.grants().lines())
            .map(|line| super::one_line(&line, ALSO_CHANGED_MAX_BYTES))
            .take(CONFIGURATION_VERSION_ALSO_CHANGED_MAX)
            .collect()
    }

    pub(super) fn proposed_step_title(&self, project_id: &str, id: &str) -> Option<String> {
        let proposal = self
            .store
            .workflow_assistant_conversation(project_id)?
            .proposal
            .as_ref()
            .filter(|proposal| proposal.state == WorkflowProposalState::Open)?;
        content_of(proposal)
            .ok()?
            .workflow?
            .steps
            .into_iter()
            .find(|step| step.id == id)
            .map(|step| step.title)
    }

    pub(super) fn proposal_value(&self, project_id: &str, proposal: &WorkflowProposal) -> Value {
        let open = proposal.state == WorkflowProposalState::Open;
        let content = content_of(proposal).unwrap_or_default();
        let mut value = json!({
            "id": proposal.id,
            "title": proposal.title,
            "movedOn": open && proposal.base != self.workflow_revisions(project_id),
            "attention": if open { self.attention(project_id, &content) } else { Vec::new() },
            "content": content,
        });
        self.show_grants(open, &mut value["content"]);
        value["state"] = json!(match &proposal.state {
            WorkflowProposalState::Open => "open",
            WorkflowProposalState::Applied { actor } => {
                value["appliedBy"] = json!(actor);
                "applied"
            }
            WorkflowProposalState::Discarded => "discarded",
        });
        value
    }

    /// What an admin must not overlook: who may do more than before, and what
    /// will happen where others see it.
    fn attention(&self, project_id: &str, content: &ProposalContent) -> Vec<Value> {
        let rank = |permission: TeamAgentPermission| match permission {
            TeamAgentPermission::Read => 0,
            TeamAgentPermission::Run => 1,
            TeamAgentPermission::Write => 2,
        };
        let agents = self.effective_team_agents();
        let mut attention = Vec::new();
        for agent in &content.team_agents {
            let known = agents.iter().find(|known| known.id == agent.id);
            let from = known.map(|known| known.permission);
            if rank(agent.permission) > from.map_or(0, rank) {
                let mut row = json!({
                    "kind": "permission",
                    "teamAgentId": agent.id,
                    "teamAgentName": agent.name,
                    "to": agent.permission,
                });
                if let Some(from) = from {
                    row["from"] = json!(from);
                }
                attention.push(row);
            }
            attention.extend(actions::outside_tools_attention(agent, known));
        }
        if let Some(workflow) = &content.workflow {
            attention.extend(self.action_attention(
                project_id,
                &workflow.steps,
                &content.team_agents,
            ));
        }
        attention
    }

    /// Everything the assistant answers from. It holds configuration and the
    /// conversation: no token, no path, and nothing of other Projects.
    pub(super) fn assistant_reading(&self, project_id: &str) -> Result<Value, CoreError> {
        let conversation = self
            .store
            .workflow_assistant_conversation(project_id)
            .ok_or(CoreError::CapabilityDenied)?;
        let mut bytes = 0;
        let mut messages = conversation
            .messages
            .iter()
            .rev()
            .take(READ_MESSAGES_MAX)
            .take_while(|message| {
                bytes += message.text.len();
                bytes <= READ_MESSAGES_MAX_BYTES
            })
            .map(|message| {
                let mut row = json!({
                    "from": match message.author {
                        WorkflowAssistantAuthor::Admin { .. } => "admin",
                        WorkflowAssistantAuthor::Assistant => "you",
                    },
                    "text": message.text,
                });
                if let Some(subject) = &message.subject {
                    row["about"] = json!(subject);
                }
                row
            })
            .collect::<Vec<_>>();
        messages.reverse();
        let mut left = READ_INSTRUCTIONS_MAX_BYTES;
        let mut shortened = |text: &str| {
            let kept = text
                .char_indices()
                .map(|(at, character)| at + character.len_utf8())
                .take_while(|end| *end <= left)
                .last()
                .unwrap_or(0);
            left -= kept;
            if kept == text.len() {
                text.to_owned()
            } else {
                format!("{} [shortened]", &text[..kept])
            }
        };
        let team_agents = self
            .effective_team_agents()
            .iter()
            .map(|agent| {
                let mut row = json!(agent);
                row["instructions"] = json!(shortened(&agent.instructions));
                row
            })
            .collect::<Vec<_>>();
        let jobs = self
            .playbook_jobs(project_id)
            .iter()
            .map(|job| {
                let mut row = json!(job);
                if let Some(instructions) = &job.instructions {
                    row["instructions"] = json!(shortened(instructions));
                }
                row
            })
            .collect::<Vec<_>>();
        let last_proposal = conversation.proposal.as_ref().map(|proposal| {
            json!({
                "title": proposal.title,
                "state": match &proposal.state {
                    WorkflowProposalState::Open if proposal.base != self.workflow_revisions(project_id) => "outdated",
                    WorkflowProposalState::Open => "waiting for the admin",
                    WorkflowProposalState::Applied { .. } => "applied",
                    WorkflowProposalState::Discarded => "discarded",
                },
                "content": content_of(proposal).ok(),
            })
        });
        Ok(json!({
            "conversation": messages,
            "workflow": self.current_workflow(project_id).map_err(CoreError::Store)?,
            "lines": self.workflow_lines_reading(project_id),
            "jobs": jobs,
            "teamAgents": team_agents,
            "allowedOutsideTools": self.store.outside_tools().allowed,
            "allowedOutsideServices": self.allowed_outside_services(),
            "connectedServices": self.connected_services_reading(),
            "canRunCommands": self.enabled_run_environment(project_id).is_ok(),
            "pullRequestNeeds": self.pull_request_needs(project_id),
            "requestFlow": self.request_flow_value(project_id),
            "trackedBranches": self
                .store
                .task_source_configurations()
                .iter()
                .filter(|source| source.project_id == project_id)
                .flat_map(|source| &source.tracked_branches)
                .collect::<Vec<_>>(),
            "changeHistory": self
                .change_history_reading(project_id, termloop_platform::current_epoch_ms()),
            "lastProposal": last_proposal,
        }))
    }
}

impl CoreRuntime {
    /// The independent lines as the agent has to think of them: what starts
    /// each and which steps it holds. `null` while there is one chain.
    fn workflow_lines_reading(&self, project_id: &str) -> Value {
        let Some(playbook) = self
            .store
            .playbook_for_project(project_id)
            .filter(|playbook| playbook.independent_lines.is_some())
        else {
            return Value::Null;
        };
        playbook
            .lines()
            .iter()
            .map(|line| {
                let steps = line.steps(&playbook.milestones);
                let branch = steps
                    .first()
                    .filter(|_| line.starts_on_branch)
                    .and_then(|step| step.deterministic_check.as_ref())
                    .and_then(|check| check.base_branch.as_deref());
                json!({
                    "startsWhen": match branch {
                        Some(branch) => format!("the change reaches {branch}"),
                        None => "the pull request opens".into(),
                    },
                    "stepIds": steps.iter().map(|step| &step.id).collect::<Vec<_>>(),
                })
            })
            .collect()
    }
}

/// Projected steps as an update takes them, with nothing left to keep.
fn step_drafts(steps: Value) -> Value {
    let mut steps = naming_actions(steps);
    for step in steps.as_array_mut().into_iter().flatten() {
        if let Some(step) = step.as_object_mut() {
            step.remove("routineId");
            step.remove("trials");
        }
    }
    steps
}

fn content_of(proposal: &WorkflowProposal) -> Result<ProposalContent, CoreError> {
    serde_json::from_str(&proposal.content)
        .map_err(|_| CoreError::Store("the proposal cannot be read".into()))
}

fn completed_agent(agents: &[TeamAgent], draft: TeamAgentDraft) -> Result<TeamAgent, String> {
    let id = draft.id;
    if !termloop_domain::valid_team_agent_id(&id) {
        return Err(format!(
            "teamAgents: the id \"{id}\" must be lower-case letters, digits and -"
        ));
    }
    let known = agents.iter().find(|agent| agent.id == id);
    let (outside_tools, outside_services) = draft
        .outside_tools
        .map(tools_and_services)
        .unwrap_or_else(|| {
            known.map_or_else(Default::default, |known| {
                (known.outside_tools.clone(), known.outside_services.clone())
            })
        });
    let given = |field: &str, value: Option<String>, current: Option<&String>| {
        value
            .or_else(|| current.cloned())
            .ok_or_else(|| format!("teamAgents: the new agent \"{id}\" needs {field}"))
    };
    let chosen = |value: Option<Option<String>>, current: Option<&Option<String>>| {
        value
            .unwrap_or_else(|| current.cloned().flatten())
            .filter(|value| value != "default")
    };
    Ok(TeamAgent {
        name: given("name", draft.name, known.map(|agent| &agent.name))?,
        description: given(
            "description",
            draft.description,
            known.map(|agent| &agent.description),
        )?,
        instructions: given(
            "instructions",
            draft.instructions,
            known.map(|agent| &agent.instructions),
        )?,
        provider: given(
            "provider",
            draft.provider,
            known.map(|agent| &agent.provider),
        )?,
        model: chosen(draft.model, known.map(|agent| &agent.model)),
        reasoning: chosen(draft.reasoning, known.map(|agent| &agent.reasoning)),
        permission: draft
            .permission
            .or(known.map(|agent| agent.permission))
            .unwrap_or_default(),
        outside_tools,
        outside_services,
        id,
    })
}

fn new_step(id: String) -> PlaybookMilestoneDraft {
    PlaybookMilestoneDraft {
        id,
        title: String::new(),
        gate: PlaybookGateKind::Automatic,
        complete_when: String::new(),
        while_waiting: PlaybookWhileWaitingDraft {
            mode: RoutineActionHandling::Off,
            instructions: String::new(),
        },
        retry_delay_seconds: NEW_STEP_RETRY_DELAY_SECONDS,
        approver: None,
        deterministic_check: None,
        agent_report: PlaybookAgentReportPolicy::Off,
        rewind: None,
        restart_on_new_pull_request: false,
        keep_watching: None,
        evaluator_models: None,
        team_agent_id: None,
        fixer_team_agent_id: None,
        fixer_job: Some(None),
        active_hours: None,
        steward_delivery: Default::default(),
        on_enter: None,
        check_id: None,
        on_yes: Default::default(),
        on_no: Default::default(),
        on_yes_actions: Some(Vec::new()),
        on_no_actions: Some(Vec::new()),
        ways: None,
    }
}

fn completed_step(
    existing: Option<&PlaybookMilestoneDraft>,
    draft: StepDraft,
    jobs: &[Job],
) -> Result<PlaybookMilestoneDraft, String> {
    if existing.is_none()
        && (draft.id.is_empty()
            || draft.id.len() > termloop_domain::PLAYBOOK_ENTRY_ID_MAX_BYTES
            || !draft
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    {
        return Err(format!(
            "steps: the id \"{}\" must be 1 to 64 letters, digits, - and _",
            draft.id
        ));
    }
    let mut step = existing.cloned().unwrap_or_else(|| new_step(draft.id));
    let was_a_wait = step.deterministic_check.is_some();
    if let Some(title) = draft.title {
        step.title = title.trim().to_owned();
    }
    if step.title.is_empty() || step.title.len() > PLAYBOOK_TITLE_MAX_BYTES {
        return Err(format!(
            "step \"{}\": give it a title of 1 to {PLAYBOOK_TITLE_MAX_BYTES} bytes",
            step.id
        ));
    }
    let wrong = |problem: &str| format!("step \"{}\": {problem}", step.title);
    // A step names the fact itself, or takes a new Job's.
    let mut asked = false;
    match draft.check_id {
        Some(Some(id)) => {
            let job = jobs
                .iter()
                .find(|job| job.id == id)
                .filter(|job| matches!(job.kind, JobKind::Ask | JobKind::Wait))
                .ok_or_else(|| wrong(&format!("there is no ask or wait Job \"{id}\"")))?;
            if step.check_id.as_ref() != Some(&id) {
                step.deterministic_check = job.deterministic_check.clone();
                step.complete_when = job.question.clone().unwrap_or_default();
                asked = true;
            }
            step.check_id = Some(id);
        }
        Some(None) => step.check_id = None,
        None => {}
    }
    if let Some(check) = draft.deterministic_check {
        step.deterministic_check = check;
    }
    if let Some(question) = draft.complete_when {
        step.complete_when = question.replace("\r\n", "\n").trim().to_owned();
        asked = true;
    }
    if let Some(seconds) = draft.retry_delay_seconds {
        if !(PLAYBOOK_RETRY_DELAY_MIN_SECONDS..=PLAYBOOK_RETRY_DELAY_MAX_SECONDS).contains(&seconds)
        {
            return Err(wrong(&format!(
                "retryDelaySeconds must be from {PLAYBOOK_RETRY_DELAY_MIN_SECONDS} to {PLAYBOOK_RETRY_DELAY_MAX_SECONDS}"
            )));
        }
        step.retry_delay_seconds = seconds;
    }
    step.keep_watching = draft.keep_watching.or(step.keep_watching);
    if let Some(check) = &step.deterministic_check {
        if check.kind == PlaybookDeterministicCheckKind::ChangeReachedBranch
            && check
                .base_branch
                .as_deref()
                .is_none_or(|branch| branch.trim().is_empty())
        {
            return Err(wrong(
                "name the branch the change must reach in deterministicCheck.baseBranch",
            ));
        }
        if matches!(draft.team_agent_id, Some(Some(_)))
            || matches!(draft.fixer_team_agent_id, Some(Some(_)))
        {
            return Err(wrong(
                "TermLoop reads this answer itself, so no agent answers it or works after a no; put an agent on an ask step",
            ));
        }
        let fact = fact(check);
        step.team_agent_id = None;
        step.fixer_team_agent_id = None;
        step.fixer_job = Some(None);
        step.evaluator_models = None;
        step.complete_when = fact;
    } else {
        if was_a_wait && !asked {
            return Err(wrong("say in completeWhen what must be true for a yes"));
        }
        if step.complete_when.is_empty() || step.complete_when.len() > TRACKER_PROMPT_MAX_BYTES {
            return Err(wrong(&format!(
                "completeWhen: write 1 to {TRACKER_PROMPT_MAX_BYTES} bytes"
            )));
        }
        if let Some(agent) = draft.team_agent_id {
            step.team_agent_id = agent;
        }
        if let Some(agent) = draft.fixer_team_agent_id {
            step.fixer_team_agent_id = agent;
        }
        if let Some(job) = draft.fixer_job {
            let job = job
                .map(|job| fixer_job(job, jobs))
                .transpose()
                .map_err(|problem| wrong(&problem))?;
            if step.fixer_team_agent_id.is_none()
                && let Some((_, agent)) = &job
            {
                step.fixer_team_agent_id = agent.clone();
            }
            step.fixer_job = Some(job.map(|(job, _)| job));
        }
        if step.fixer_team_agent_id.is_none() {
            if step.fixer_job.iter().flatten().next().is_some() {
                return Err(format!(
                    "step \"{}\": fixerJob needs a fixerTeamAgentId with the permission write",
                    step.title
                ));
            }
        } else if step.team_agent_id.is_none() {
            return Err(format!(
                "step \"{}\": a step with a fixerTeamAgentId needs a teamAgentId that judges",
                step.title
            ));
        }
    }
    if let Some(exit) = draft.on_yes {
        step.on_yes = exit.unwrap_or_default();
    }
    if let Some(exit) = draft.on_no {
        step.on_no = exit.unwrap_or_default();
    }
    for (field, drafts, actions) in [
        (
            "onYesActions",
            draft.on_yes_actions,
            &mut step.on_yes_actions,
        ),
        ("onNoActions", draft.on_no_actions, &mut step.on_no_actions),
    ] {
        if let Some(drafts) = drafts {
            *actions = Some(
                completed_actions(drafts, jobs)
                    .map_err(|problem| format!("{field} of step \"{}\": {problem}", step.title))?,
            );
        }
    }
    if let Some(ways) = draft.ways {
        for way in ways.iter().filter_map(|draft| draft.way.as_ref()) {
            if let Some(problem) = way.problem() {
                return Err(format!("ways of step \"{}\": {problem}", step.title));
            }
        }
        step.ways = Some(ways);
    }
    Ok(step)
}

/// What the step's fixer does, with the agent the Job suggests.
fn fixer_job(
    draft: FixerJobDraft,
    jobs: &[Job],
) -> Result<(PlaybookStepFixerJob, Option<String>), String> {
    let job = draft
        .job_id
        .as_ref()
        .map(|id| {
            jobs.iter()
                .find(|job| job.id == *id && job.kind == JobKind::Do)
                .ok_or_else(|| format!("there is no do Job \"{id}\""))
        })
        .transpose()?;
    let made = PlaybookStepFixerJob {
        job_id: draft.job_id.clone(),
        name: draft
            .name
            .or_else(|| job.map(|job| job.name.clone()))
            .ok_or("fixerJob needs a jobId, or a name and instructions")?
            .trim()
            .to_owned(),
        instructions: draft
            .instructions
            .or_else(|| job.and_then(|job| job.instructions.clone()))
            .ok_or("fixerJob needs a jobId, or a name and instructions")?
            .replace("\r\n", "\n")
            .trim()
            .to_owned(),
    };
    if made.is_valid() {
        Ok((made, job.and_then(|job| job.team_agent_id.clone())))
    } else {
        Err("fixerJob: its name or instructions are empty, too long, or not plain text".into())
    }
}

/// What a step that TermLoop answers itself says it waits for.
fn fact(check: &PlaybookDeterministicCheck) -> String {
    let branch = check.base_branch.as_deref();
    let into = branch.map_or_else(String::new, |branch| format!(" into {branch}"));
    match check.kind {
        PlaybookDeterministicCheckKind::PullRequestOpen => {
            format!("A pull request{into} is open.")
        }
        PlaybookDeterministicCheckKind::PullRequestChecksPassing => {
            format!("CI is green on the pull request{into}.")
        }
        PlaybookDeterministicCheckKind::PullRequestMerged => {
            format!("The pull request is merged{into}.")
        }
        PlaybookDeterministicCheckKind::BranchCommitted => {
            "The branch has a commit of its own.".into()
        }
        PlaybookDeterministicCheckKind::ChangeReachedBranch => {
            format!("The change reached {}.", branch.unwrap_or("the branch"))
        }
    }
}
