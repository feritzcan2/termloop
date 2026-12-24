//! What a proposed step does once it is answered: completed from what the
//! assistant wrote, and told to the admin before anything is applied.

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{
    PlaybookActionRecipient, PlaybookAgentAction, PlaybookPullRequestAction, PlaybookStepAction,
    PlaybookStepActionKind, PlaybookStepAnswer, TeamAgent,
};

use crate::CoreRuntime;
use crate::companion_integrations::playbook::PlaybookMilestoneDraft;
use crate::companion_integrations::playbook_jobs::{Job, JobKind};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ActionDraft {
    kind: PlaybookStepActionKind,
    text: Option<String>,
    job_id: Option<String>,
    name: Option<String>,
    team_agent_id: Option<String>,
    instructions: Option<String>,
    tools: Option<Vec<String>>,
    repository: Option<bool>,
    waits: Option<bool>,
    continues_step: Option<String>,
}

pub(super) fn completed_actions(
    drafts: Vec<ActionDraft>,
    jobs: &[Job],
) -> Result<Vec<PlaybookStepAction>, String> {
    drafts
        .into_iter()
        .map(|draft| match draft.kind {
            PlaybookStepActionKind::Comment => comment(draft),
            PlaybookStepActionKind::Agent => agent_action(draft, jobs),
            PlaybookStepActionKind::PullRequest => pull_request_action(draft, jobs),
        })
        .collect()
}

fn comment(draft: ActionDraft) -> Result<PlaybookStepAction, String> {
    if draft.job_id.is_some()
        || draft.name.is_some()
        || draft.team_agent_id.is_some()
        || draft.instructions.is_some()
        || draft.tools.is_some()
        || draft.repository.is_some()
        || draft.waits.is_some()
        || draft.continues_step.is_some()
    {
        return Err("a comment action has only a text".into());
    }
    Ok(PlaybookStepAction::Comment {
        text: draft.text.ok_or("a comment action needs a text")?,
    })
}

/// What the assistant writes among the tools of an action for the developer:
/// its tool has no field for a recipient.
const TO_DEVELOPER: &str = "recipient: developer";

fn agent_action(mut draft: ActionDraft, jobs: &[Job]) -> Result<PlaybookStepAction, String> {
    const INCOMPLETE: &str = "an agent action needs the jobId of an act Job, or a name, instructions, and tools or repository true";
    if draft.text.is_some() || draft.waits.is_some() {
        return Err("an agent action has instructions and neither text nor waits".into());
    }
    let mut recipient = None;
    if let Some(tools) = &mut draft.tools {
        tools.retain(|tool| {
            let is_recipient = tool.trim() == TO_DEVELOPER;
            if is_recipient {
                recipient = Some(PlaybookActionRecipient::Developer);
            }
            !is_recipient
        });
    }
    // With nothing else beside it, the tools are the Job's.
    let own_tools = draft
        .tools
        .take_if(|tools| recipient.is_none() || !tools.is_empty() || draft.job_id.is_none());
    let repository = draft.repository == Some(true);
    let job = draft
        .job_id
        .as_ref()
        .map(|id| {
            jobs.iter()
                .find(|job| job.id == *id && job.kind == JobKind::Act)
                .ok_or_else(|| format!("there is no act Job \"{id}\""))
        })
        .transpose()?;
    let (tools, outside_services) = own_tools
        .or_else(|| job.and_then(|job| job.tools.clone()))
        // One that works with the repository may need no other tool.
        .or_else(|| repository.then(Vec::new))
        .map(super::tools_and_services)
        .ok_or(INCOMPLETE)?;
    Ok(PlaybookStepAction::Agent(PlaybookAgentAction {
        name: draft
            .name
            .or_else(|| job.map(|job| job.name.clone()))
            .ok_or(INCOMPLETE)?,
        team_agent_id: draft
            .team_agent_id
            .or_else(|| job.and_then(|job| job.team_agent_id.clone())),
        instructions: draft
            .instructions
            .or_else(|| job.and_then(|job| job.instructions.clone()))
            .ok_or(INCOMPLETE)?,
        recipient,
        tools,
        outside_services,
        repository,
        job_id: draft.job_id,
        continues_step: draft.continues_step,
    }))
}

fn pull_request_action(draft: ActionDraft, jobs: &[Job]) -> Result<PlaybookStepAction, String> {
    const INCOMPLETE: &str =
        "a pullRequest action needs the jobId of a pullRequest Job, or a name and instructions";
    if draft.continues_step.is_some() {
        return Err("a pullRequest action always starts fresh; leave continuesStep out".into());
    }
    if draft.text.is_some() || draft.tools.is_some() || draft.repository.is_some() {
        return Err(
            "a pullRequest action has instructions and neither text, tools, nor repository".into(),
        );
    }
    let job = draft
        .job_id
        .as_ref()
        .map(|id| {
            jobs.iter()
                .find(|job| job.id == *id && job.kind == JobKind::PullRequest)
                .ok_or_else(|| format!("there is no pullRequest Job \"{id}\""))
        })
        .transpose()?;
    Ok(PlaybookStepAction::PullRequest(PlaybookPullRequestAction {
        name: draft
            .name
            .or_else(|| job.map(|job| job.name.clone()))
            .ok_or(INCOMPLETE)?,
        team_agent_id: draft
            .team_agent_id
            .or_else(|| job.and_then(|job| job.team_agent_id.clone()))
            .ok_or("a pullRequest action needs a teamAgentId whose permission is write")?,
        instructions: draft
            .instructions
            .or_else(|| job.and_then(|job| job.instructions.clone()))
            .ok_or(INCOMPLETE)?,
        waits: draft.waits.ok_or(
            "a pullRequest action needs waits: whether the change waits until that pull request landed or goes on without it",
        )?,
        job_id: draft.job_id,
    }))
}

/// Whole services stand in the content's own list and not here.
fn name_tools(row: &mut Value, tools: &[String]) {
    if !tools.is_empty() {
        row["tools"] = json!(tools);
    }
}

/// A Team agent that gets to read more outside TermLoop than it can now.
pub(super) fn outside_tools_attention(
    agent: &TeamAgent,
    known: Option<&TeamAgent>,
) -> Option<Value> {
    let more = agent
        .outside_tools
        .iter()
        .any(|tool| !known.is_some_and(|known| known.outside_tools.contains(tool)))
        || agent
            .outside_services
            .iter()
            .any(|service| !known.is_some_and(|known| known.outside_services.contains(service)));
    more.then(|| {
        let mut row = json!({
            "kind": "outsideTools",
            "teamAgentId": agent.id,
            "teamAgentName": agent.name,
        });
        name_tools(&mut row, &agent.outside_tools);
        row
    })
}

impl CoreRuntime {
    /// New words that will be public, new things an agent will do outside
    /// TermLoop, and new pull requests, with everything the agent is told and
    /// may use.
    pub(super) fn action_attention(
        &self,
        project_id: &str,
        steps: &[PlaybookMilestoneDraft],
        proposed_agents: &[TeamAgent],
    ) -> Vec<Value> {
        let current = self.store.playbook_for_project(project_id);
        let name_agent = |row: &mut Value, id: &str| {
            row["teamAgentId"] = json!(id);
            let known = self.effective_team_agents();
            if let Some(agent) = proposed_agents
                .iter()
                .chain(&known)
                .find(|agent| agent.id == id)
            {
                row["teamAgentName"] = json!(agent.name);
            }
        };
        let mut attention = Vec::new();
        for step in steps {
            let known = current
                .and_then(|current| current.milestones.iter().find(|known| known.id == step.id));
            for (answer, actions, now) in [
                (
                    PlaybookStepAnswer::Yes,
                    &step.on_yes_actions,
                    known.map(|known| &known.on_yes_actions),
                ),
                (
                    PlaybookStepAnswer::No,
                    &step.on_no_actions,
                    known.map(|known| &known.on_no_actions),
                ),
            ] {
                for action in actions.iter().flatten() {
                    if now.is_some_and(|now| now.contains(action)) {
                        continue;
                    }
                    let mut row = json!({
                        "milestoneId": step.id,
                        "milestoneTitle": step.title,
                        "answer": answer,
                    });
                    match action {
                        PlaybookStepAction::Comment { text } => {
                            row["kind"] = json!("publicComment");
                            row["text"] = json!(text);
                        }
                        PlaybookStepAction::Agent(action) => {
                            row["kind"] = json!("outsideAction");
                            row["actionName"] = json!(action.name);
                            row["instructions"] = json!(action.instructions);
                            name_tools(&mut row, &action.tools);
                            if let Some(id) = &action.team_agent_id {
                                name_agent(&mut row, id);
                            }
                        }
                        PlaybookStepAction::PullRequest(action) => {
                            row["kind"] = json!("opensPullRequest");
                            row["actionName"] = json!(action.name);
                            row["instructions"] = json!(action.instructions);
                            row["waits"] = json!(action.waits);
                            let needs = self.pull_request_needs(project_id);
                            if !needs.is_empty() {
                                row["needs"] = json!(needs);
                            }
                            name_agent(&mut row, &action.team_agent_id);
                        }
                    }
                    attention.push(row);
                }
            }
        }
        attention
    }
}
