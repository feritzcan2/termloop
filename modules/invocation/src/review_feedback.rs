//! What reviewers still ask for, given to the agents that decide or fix a
//! step TermLoop keeps watching. Its texts are written by people on GitHub:
//! each piece is one JSON object on its own line, cleaned and bounded like a
//! CI check, so none can end its line or leave the block around it.

use serde::Serialize;

use super::*;

pub(super) const PLAYBOOK_REVIEW_FEEDBACK_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.playbook-review-feedback",
    version: 1,
    authored_body: include_str!(
        "../../../resources/prompts/builtin.agent.playbook-review-feedback.md"
    ),
};

/// One piece's text.
pub const PLAYBOOK_REVIEW_FEEDBACK_TEXT_MAX_BYTES: usize = 2 * 1024;
/// The whole block. The prompt is one command-line argument.
pub const PLAYBOOK_REVIEW_FEEDBACK_BLOCK_MAX_BYTES: usize = 16 * 1024;
const VALUE_MAX_BYTES: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybookReviewFeedback {
    /// It could not be read; nothing is known.
    Unavailable,
    Read {
        /// `None` while GitHub does not know.
        conflicting: Option<bool>,
        /// Oldest first.
        items: Vec<PlaybookReviewFeedbackItem>,
        /// False when there is older feedback.
        complete: bool,
    },
}

/// One piece of feedback of somebody the repository trusts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookReviewFeedbackItem {
    pub kind: PlaybookReviewFeedbackKind,
    pub author: String,
    pub path: Option<String>,
    pub line: Option<u64>,
    /// `None` when its text could not be read.
    pub text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookReviewFeedbackKind {
    ChangesRequested,
    Comment,
    AuthorReply,
}

#[derive(Serialize)]
struct FeedbackLine {
    kind: PlaybookReviewFeedbackKind,
    author: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<u64>,
    text: Option<String>,
}

/// The newest pieces that fit the block, oldest first, and how many.
fn feedback_block(items: &[PlaybookReviewFeedbackItem]) -> (usize, String) {
    let clean = |value: &str, max_bytes| {
        let value = value
            .chars()
            .filter(|character| {
                *character == '\n' || !termloop_domain::is_unsafe_display_character(*character)
            })
            .collect::<String>();
        playbook_evaluation::bounded(value.trim(), max_bytes).to_owned()
    };
    let mut used = 0;
    let mut lines = items
        .iter()
        .rev()
        .map(|item| {
            serde_json::to_string(&FeedbackLine {
                kind: item.kind,
                author: clean(&item.author, VALUE_MAX_BYTES),
                path: item
                    .path
                    .as_deref()
                    .map(|path| clean(path, VALUE_MAX_BYTES)),
                line: item.line,
                text: item
                    .text
                    .as_deref()
                    .map(|text| clean(text, PLAYBOOK_REVIEW_FEEDBACK_TEXT_MAX_BYTES)),
            })
            .expect("strings serialize")
        })
        .take_while(|line| {
            used += line.len() + 1;
            used <= PLAYBOOK_REVIEW_FEEDBACK_BLOCK_MAX_BYTES
        })
        .collect::<Vec<_>>();
    lines.reverse();
    (lines.len(), lines.join("\n"))
}

/// Appends the section to a run's rendered prompt and names its bindings.
/// Without feedback, for a step that is not watched, both stay as they were.
pub(super) fn append_review_feedback(
    feedback: Option<&PlaybookReviewFeedback>,
    bindings: &mut Vec<(String, String)>,
    rendered: &mut String,
) -> Result<(), InvocationError> {
    let (state, conflict, listed, block) = match feedback {
        None => return Ok(()),
        Some(PlaybookReviewFeedback::Unavailable) => {
            ("notRead", "notRead", "null".to_owned(), String::new())
        }
        Some(PlaybookReviewFeedback::Read {
            conflicting,
            items,
            complete,
        }) => {
            let (listed, block) = feedback_block(items);
            (
                "read",
                match conflicting {
                    Some(true) => "yes",
                    Some(false) => "no",
                    None => "unknown",
                },
                format!(
                    "{listed} of {}{}",
                    items.len(),
                    if *complete { "" } else { " newest" }
                ),
                block,
            )
        }
    };
    let template = &PLAYBOOK_REVIEW_FEEDBACK_TEMPLATE;
    assistant::validate_template_asset(template)?;
    let values = [
        ("review_state", state),
        ("review_conflict", conflict),
        ("review_listed", listed.as_str()),
        ("review_feedback", block.as_str()),
    ];
    let section = bind_ordered(template.body(), &values)?;
    rendered.push_str("\n\n");
    rendered.push_str(section.trim());
    bindings.extend(values.map(|(name, value)| (name.to_owned(), value.to_owned())));
    bindings.extend([
        (
            "reviewFeedbackTemplateRef".to_owned(),
            template.id.to_owned(),
        ),
        (
            "reviewFeedbackTemplateVersion".to_owned(),
            template.version.to_string(),
        ),
    ]);
    Ok(())
}
