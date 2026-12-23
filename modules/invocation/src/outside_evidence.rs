//! The section that tells an unattended evaluator which tools of its
//! account's services it may read evidence with.

use super::*;

pub(super) const PLAYBOOK_EVALUATOR_OUTSIDE_TOOLS_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-evaluator-outside-tools",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-evaluator-outside-tools.md"
    ),
};

/// The outside tools of the Team agent the run decides as.
pub(super) fn outside_tools(context: &PlaybookEvaluatorTaskContext) -> &[String] {
    context
        .team_agent
        .as_ref()
        .map_or(&[], |agent| agent.outside_tools.as_slice())
}

/// Appends the section and returns its bindings; without tools the prompt
/// stays as it is.
pub(super) fn append_outside_tools(
    tools: &[String],
    delivered: &mut String,
) -> Result<Option<[(&'static str, String); 3]>, InvocationError> {
    if tools.is_empty() {
        return Ok(None);
    }
    if tools.len() > termloop_domain::OUTSIDE_ACTION_TOOLS_MAX
        || !tools
            .iter()
            .all(|tool| termloop_domain::valid_outside_tool(tool))
    {
        return Err(InvocationError::InvalidPromptBinding);
    }
    let template = &PLAYBOOK_EVALUATOR_OUTSIDE_TOOLS_TEMPLATE;
    assistant::validate_template_asset(template)?;
    let names = tools
        .iter()
        .map(|tool| format!("`{tool}`"))
        .collect::<Vec<_>>()
        .join(", ");
    delivered.push_str("\n\n");
    delivered.push_str(bind_ordered(template.body(), &[("outside_tools", &names)])?.trim());
    Ok(Some([
        ("outside_tools", names),
        ("outsideToolsTemplateRef", template.id.to_owned()),
        ("outsideToolsTemplateVersion", template.version.to_string()),
    ]))
}
