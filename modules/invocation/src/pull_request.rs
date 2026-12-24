//! What a pull request says about itself, given to the agents that judge or
//! fix it, and whether they may ask GitHub for more. Everything in it was
//! written by people: each value is one JSON string or list on its own line,
//! cleaned and bounded, so none can end its line or pose as TermLoop's
//! instructions.

use super::*;

pub(super) const PLAYBOOK_PULL_REQUEST_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-pull-request",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-pull-request.md"
    ),
};

/// Added only where the server's own `gh` login reads the repository.
pub(super) const PLAYBOOK_GITHUB_CLI_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-github-cli",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.playbook-github-cli.md"),
};

/// The description as JSON text. The prompt is one command-line argument,
/// whose length the operating system bounds.
pub const PLAYBOOK_PULL_REQUEST_DESCRIPTION_MAX_BYTES: usize = 16 * 1024;
const VALUE_MAX_BYTES: usize = 1_024;
const LABEL_MAX_BYTES: usize = 100;
const LABELS_MAX: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybookPullRequest {
    /// It could not be read; nothing is known.
    Unavailable,
    Read {
        title: String,
        /// Empty when it has none.
        description: String,
        /// `None` for a deleted account.
        author: Option<String>,
        base_branch: String,
        head_branch: String,
        draft: bool,
        labels: Vec<String>,
    },
}

/// The beginning of `text` without control and invisible characters other
/// than line breaks, at most `max_bytes` long as JSON text, and whether
/// anything was cut off.
pub(super) fn clean_head(text: &str, max_bytes: usize) -> (String, bool) {
    let text = text.replace("\r\n", "\n");
    let mut used = 0;
    let mut kept = String::new();
    for character in text.trim().chars() {
        let character = match character {
            '\t' | '\r' => ' ',
            character => character,
        };
        if character != '\n' && termloop_domain::is_unsafe_display_character(character) {
            continue;
        }
        used += match character {
            '\n' | '"' | '\\' => 2,
            character => character.len_utf8(),
        };
        if used > max_bytes {
            return (kept, true);
        }
        kept.push(character);
    }
    (kept, false)
}

fn json(value: &str, max_bytes: usize) -> String {
    serde_json::to_string(&clean_head(value, max_bytes).0).expect("a string serializes")
}

fn values(pull_request: &PlaybookPullRequest) -> [(&'static str, String); 9] {
    let null = || "null".to_owned();
    let [
        state,
        title,
        author,
        base,
        head,
        draft,
        labels,
        description_state,
        description,
    ] = match pull_request {
        PlaybookPullRequest::Unavailable => [
            "notRead".into(),
            null(),
            null(),
            null(),
            null(),
            null(),
            null(),
            "notRead".into(),
            null(),
        ],
        PlaybookPullRequest::Read {
            title,
            description,
            author,
            base_branch,
            head_branch,
            draft,
            labels,
        } => {
            let (description, cut) =
                clean_head(description, PLAYBOOK_PULL_REQUEST_DESCRIPTION_MAX_BYTES);
            let labels = labels
                .iter()
                .take(LABELS_MAX)
                .map(|label| clean_head(label, LABEL_MAX_BYTES).0)
                .collect::<Vec<_>>();
            [
                "read".into(),
                json(title, VALUE_MAX_BYTES),
                author
                    .as_deref()
                    .map_or_else(null, |author| json(author, VALUE_MAX_BYTES)),
                json(base_branch, VALUE_MAX_BYTES),
                json(head_branch, VALUE_MAX_BYTES),
                draft.to_string(),
                serde_json::to_string(&labels).expect("strings serialize"),
                if cut {
                    "cut"
                } else if description.is_empty() {
                    "empty"
                } else {
                    "whole"
                }
                .into(),
                if description.is_empty() {
                    null()
                } else {
                    serde_json::to_string(&description).expect("a string serializes")
                },
            ]
        }
    };
    [
        ("pull_request_state", state),
        ("pull_request_title", title),
        ("pull_request_author", author),
        ("pull_request_base_branch", base),
        ("pull_request_head_branch", head),
        ("pull_request_draft", draft),
        ("pull_request_labels", labels),
        ("pull_request_description_state", description_state),
        ("pull_request_description", description),
    ]
}

/// Appends the section, and the one about `gh` where that may be used, to a
/// run's rendered prompt and names their bindings.
pub(super) fn append_pull_request(
    pull_request: &PlaybookPullRequest,
    github_cli: bool,
    bindings: &mut Vec<(String, String)>,
    rendered: &mut String,
) -> Result<(), InvocationError> {
    let template = &PLAYBOOK_PULL_REQUEST_TEMPLATE;
    assistant::validate_template_asset(template)?;
    let values = values(pull_request);
    let ordered = values
        .each_ref()
        .map(|(name, value)| (*name, value.as_str()));
    rendered.push_str("\n\n");
    rendered.push_str(bind_ordered(template.body(), &ordered)?.trim());
    bindings.extend(values.map(|(name, value)| (name.to_owned(), value)));
    bindings.extend([
        ("pullRequestTemplateRef".to_owned(), template.id.to_owned()),
        (
            "pullRequestTemplateVersion".to_owned(),
            template.version.to_string(),
        ),
    ]);
    if github_cli {
        let template = &PLAYBOOK_GITHUB_CLI_TEMPLATE;
        assistant::validate_template_asset(template)?;
        rendered.push_str("\n\n");
        rendered.push_str(template.body().trim());
        bindings.extend([
            ("githubCliTemplateRef".to_owned(), template.id.to_owned()),
            (
                "githubCliTemplateVersion".to_owned(),
                template.version.to_string(),
            ),
        ]);
    }
    Ok(())
}
