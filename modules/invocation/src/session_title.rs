//! The occasional check that asks an Agent whether its Session's sidebar title
//! still names the current work.

use crate::{InvocationError, PromptTemplate};

pub(super) const SESSION_TITLE_CHECK_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.session-title-check",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.session-title-check.md"),
};

/// The context added beside one user prompt, naming the title shown now.
pub fn session_title_check_context(title: &str) -> Result<String, InvocationError> {
    if title.trim().is_empty() || title.len() > 1_024 || title.chars().any(char::is_control) {
        return Err(InvocationError::InvalidPromptBinding);
    }
    let template = &SESSION_TITLE_CHECK_TEMPLATE;
    crate::assistant::validate_template_asset(template)?;
    crate::bind_ordered(template.body(), &[("title", title)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_shows_the_exact_title_and_names_the_tool() {
        let context = session_title_check_context("Fix {{title}} login").unwrap();
        assert!(context.contains("\nFix {{title}} login\n"));
        assert!(context.contains("`set_session_title`"));
        assert!(context.starts_with("TermLoop title check."));
        assert!(session_title_check_context(" ").is_err());
        assert!(session_title_check_context("a\nb").is_err());
    }
}
