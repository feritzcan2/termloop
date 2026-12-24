//! The built-in Team agents' default definitions, and the section that tells
//! an unattended evaluator which Team agent it runs as.

use super::*;
use termloop_domain::{
    TEAM_AGENT_ENVIRONMENT_VERIFIER_ID, TEAM_AGENT_INSTRUCTIONS_MAX_BYTES,
    TEAM_AGENT_PR_REVIEWER_ID, TEAM_AGENT_PRODUCT_OWNER_ID, TeamAgent, TeamAgentPermission,
};

pub(super) const PR_REVIEWER_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.team-agent.pr-reviewer",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.team-agent.pr-reviewer.md"),
};

pub(super) const ENVIRONMENT_VERIFIER_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.team-agent.environment-verifier",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.team-agent.environment-verifier.md"
    ),
};

pub(super) const PRODUCT_OWNER_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.team-agent.product-owner",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.team-agent.product-owner.md"),
};

pub(super) const PLAYBOOK_EVALUATOR_TEAM_AGENT_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-evaluator-team-agent",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-evaluator-team-agent.md"
    ),
};

/// The Team agent an unattended evaluator runs as. Both values are admin
/// configuration of this server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookEvaluatorTeamAgent {
    pub name: String,
    pub instructions: String,
    /// Exact names of tools of its account's services. Only an unattended
    /// Claude run that decides a step gets them.
    pub outside_tools: Vec<String>,
}

/// The built-in Team agents as a fresh server has them, in display order.
pub fn built_in_team_agents() -> Vec<TeamAgent> {
    [
        (
            TEAM_AGENT_PR_REVIEWER_ID,
            "PR Reviewer",
            "Reviews a pull request's change before it is merged.",
            &PR_REVIEWER_TEMPLATE,
        ),
        (
            TEAM_AGENT_ENVIRONMENT_VERIFIER_ID,
            "Environment Verifier",
            "Checks that a merged change works where its branch is deployed.",
            &ENVIRONMENT_VERIFIER_TEMPLATE,
        ),
        (
            TEAM_AGENT_PRODUCT_OWNER_ID,
            "Product Owner",
            "Talks with people about what they ask for and writes its definition.",
            &PRODUCT_OWNER_TEMPLATE,
        ),
    ]
    .into_iter()
    .map(|(id, name, description, template)| TeamAgent {
        id: id.to_owned(),
        name: name.to_owned(),
        description: description.to_owned(),
        instructions: default_instructions(template).to_owned(),
        provider: "claude".to_owned(),
        model: None,
        reasoning: None,
        permission: TeamAgentPermission::Read,
        outside_tools: Vec::new(),
        outside_services: Vec::new(),
    })
    .collect()
}

/// An asset's text below its `## Instructions` heading.
pub(super) fn default_instructions(template: &PromptTemplate) -> &'static str {
    template
        .authored_body
        .split_once("## Instructions\n")
        .map_or(template.authored_body, |(_, instructions)| instructions)
        .trim()
}

/// Appends `template`, the Team agent's section, to a run's rendered prompt
/// and names its bindings. Without a Team agent both stay as they were.
pub(super) fn append_team_agent(
    template: &PromptTemplate,
    team_agent: Option<&PlaybookEvaluatorTeamAgent>,
    bindings: &mut Vec<(String, String)>,
    rendered: &mut String,
) -> Result<(), InvocationError> {
    let Some(team_agent) = team_agent else {
        return Ok(());
    };
    let name = team_agent.name.trim();
    let instructions = team_agent.instructions.trim();
    if name.is_empty()
        || name.chars().any(char::is_control)
        || instructions.is_empty()
        || instructions.len() > TEAM_AGENT_INSTRUCTIONS_MAX_BYTES
    {
        return Err(InvocationError::InvalidPromptBinding);
    }
    assistant::validate_template_asset(template)?;
    let section = bind_ordered(
        template.body(),
        &[("agent_name", name), ("agent_instructions", instructions)],
    )?;
    rendered.push_str("\n\n");
    rendered.push_str(section.trim_end());
    bindings.extend([
        ("agent_name".to_owned(), name.to_owned()),
        ("agent_instructions".to_owned(), instructions.to_owned()),
        ("teamAgentTemplateRef".to_owned(), template.id.to_owned()),
        (
            "teamAgentTemplateVersion".to_owned(),
            template.version.to_string(),
        ),
    ]);
    Ok(())
}
