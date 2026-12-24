//! TermLoop's messages as Slack blocks. Everything an agent or a person wrote
//! is escaped and never parsed for names or links, so nothing in it can ping
//! a channel or dress up a link.

use serde_json::{Value, json};

use super::event::{ACTION_APPROVE, ACTION_CHANGE};
use super::{PostMark, SlackBody};

/// Slack takes 3,000 characters in one section.
const SECTION_MAX: usize = 2_900;
/// Slack takes 50 blocks in one message, and far less text than 50 sections.
const BLOCKS_MAX: usize = 40;
const MESSAGE_MAX: usize = 11_000;
const NOTICE_MAX: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionContent {
    pub request_id: String,
    pub definition_id: String,
    pub title: String,
    pub goal: String,
    pub acceptance_criteria: Vec<String>,
    pub out_of_scope: Vec<String>,
    pub notes: Option<String>,
    /// The Team agent that builds it as soon as it is approved, and the
    /// branch its pull request goes to.
    pub builds: Option<(String, String)>,
}

/// What TermLoop has to say in a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostContent {
    Reply {
        text: String,
        questions: Vec<String>,
        /// The agent lost its earlier conversation and read the thread again.
        started_over: bool,
        /// The definition shown before is as good as it was.
        definition_stands: bool,
    },
    Definition(DefinitionContent),
    Approved {
        by: String,
    },
    /// Somebody asked on the dashboard for something else.
    ChangeAsked {
        by: String,
        text: String,
    },
    Cancelled {
        by: String,
    },
    /// `why` is TermLoop's own fixed text.
    Failed {
        why: String,
    },
    /// What became of the work the approval started, in TermLoop's own fixed
    /// text.
    Build(String),
    PullRequest {
        number: u64,
        url: String,
    },
    /// TermLoop's own fixed text.
    Notice(String),
}

pub(super) fn escape(text: &str) -> String {
    readable(text)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Without characters that are not read but act on the text around them.
pub(super) fn readable(text: &str) -> String {
    text.chars()
        .filter(|character| {
            matches!(character, '\n' | '\t')
                || !(character.is_control()
                    || matches!(
                        character,
                        '\u{061c}'
                            | '\u{180e}'
                            | '\u{200b}'
                            | '\u{200e}'
                            | '\u{200f}'
                            | '\u{2028}'..='\u{202e}'
                            | '\u{2060}'..='\u{206f}'
                            | '\u{feff}'
                            | '\u{fff9}'..='\u{fffb}'
                    ))
        })
        .collect()
}

fn size(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Escaped pieces of at most `max`, cut at a line, else a word, else
/// anywhere, never within an entity.
fn pieces(text: &str, max: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut piece = String::new();
    let mut used = 0;
    let push = |piece: &mut String, pieces: &mut Vec<String>| {
        let done = std::mem::take(piece);
        if !done.trim().is_empty() {
            pieces.push(done.trim_end().to_owned());
        }
    };
    for character in readable(text).trim().chars() {
        let mut buffer = [0; 4];
        let next: &str = match character {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            other => other.encode_utf8(&mut buffer),
        };
        if used + size(next) > max {
            // A cut that throws away more than half the piece is worse than
            // one within a line.
            let cut = ['\n', ' ']
                .iter()
                .filter_map(|at| piece.rfind(*at))
                .find(|at| *at > piece.len() / 2);
            let rest = cut.map_or_else(String::new, |at| piece.split_off(at));
            push(&mut piece, &mut pieces);
            piece = rest.trim_start().to_owned();
            used = size(&piece);
        }
        piece.push_str(next);
        used += size(next);
    }
    push(&mut piece, &mut pieces);
    pieces
}

fn section(escaped: &str) -> Value {
    json!({
        "type": "section",
        "text": { "type": "mrkdwn", "text": escaped, "verbatim": true },
    })
}

fn context(escaped: &str) -> Value {
    json!({
        "type": "context",
        "elements": [{ "type": "mrkdwn", "text": escaped, "verbatim": true }],
    })
}

fn sections(text: &str) -> impl Iterator<Item = Value> {
    pieces(text, SECTION_MAX)
        .into_iter()
        .map(|piece| section(&piece))
}

/// `heading` is TermLoop's own.
fn titled(heading: &str, text: &str) -> Vec<Value> {
    pieces(text, SECTION_MAX - 100)
        .into_iter()
        .enumerate()
        .map(|(index, piece)| {
            if index == 0 {
                section(&format!("*{heading}*\n{piece}"))
            } else {
                section(&piece)
            }
        })
        .collect()
}

fn listed(items: &[String], mark: impl Fn(usize) -> String) -> String {
    items
        .iter()
        .enumerate()
        .map(|(index, item)| format!("{} {}", mark(index), item.trim()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn button(label: &str, action: &str, value: &str, primary: bool) -> Value {
    let mut button = json!({
        "type": "button",
        "action_id": action,
        "value": value,
        "text": { "type": "plain_text", "text": label },
    });
    if primary {
        button["style"] = "primary".into();
    }
    button
}

fn definition(content: &DefinitionContent) -> Vec<Value> {
    let mut blocks = titled("Definition", &content.title);
    blocks.extend(titled("Goal", &content.goal));
    blocks.extend(titled(
        "Acceptance criteria",
        &listed(&content.acceptance_criteria, |index| {
            format!("{}.", index + 1)
        }),
    ));
    if !content.out_of_scope.is_empty() {
        blocks.extend(titled(
            "Out of scope",
            &listed(&content.out_of_scope, |_| "•".into()),
        ));
    }
    if let Some(notes) = &content.notes {
        blocks.extend(titled("Notes", notes));
    }
    let value = json!({
        "request": content.request_id,
        "definition": content.definition_id,
    })
    .to_string();
    let approve = match &content.builds {
        Some((agent, branch)) => {
            blocks.extend(line(&format!(
                "Once this is approved, {agent} writes the change and TermLoop opens a pull request to {branch}. TermLoop never merges it."
            )));
            "Approve and build"
        }
        None => "Approve",
    };
    blocks.push(json!({
        "type": "actions",
        "elements": [
            button(approve, ACTION_APPROVE, &value, true),
            button("Change", ACTION_CHANGE, &value, false),
        ],
    }));
    blocks
}

fn line(text: &str) -> Vec<Value> {
    sections(text).collect()
}

impl PostContent {
    fn blocks(&self) -> Vec<Value> {
        match self {
            Self::Reply {
                text,
                questions,
                started_over,
                definition_stands,
            } => {
                let mut blocks = line(text);
                if *definition_stands {
                    blocks.push(context(
                        "The definition above still stands and can be approved.",
                    ));
                }
                if *started_over {
                    blocks.push(context(
                        "I could not go on from where I was, so I read this thread again.",
                    ));
                }
                if !questions.is_empty() {
                    blocks.extend(titled(
                        "Questions",
                        &listed(questions, |index| format!("{}.", index + 1)),
                    ));
                    blocks.push(context("Please answer in this thread."));
                }
                blocks
            }
            Self::Definition(content) => definition(content),
            Self::ChangeAsked { by, text } => {
                let mut blocks = line(&format!("{by} asked for a change on the dashboard:"));
                blocks.extend(sections(text));
                blocks
            }
            Self::Failed { why } => {
                let mut blocks = line(why);
                blocks.push(context("Write in this thread to try again."));
                blocks
            }
            Self::PullRequest { number, url } => {
                vec![section(&format!(
                    "The change is ready to be looked at: <{}|pull request #{number}>. TermLoop never merges it.",
                    escape(url).replace('|', "")
                ))]
            }
            Self::Approved { .. } | Self::Cancelled { .. } | Self::Build(_) | Self::Notice(_) => {
                line(&self.notice())
            }
        }
    }

    /// One line for the notification.
    fn notice(&self) -> String {
        match self {
            Self::Reply { text, .. } => text.clone(),
            Self::Definition(content) => format!("Definition to approve: {}", content.title),
            Self::Approved { by } => format!("{by} approved the definition."),
            Self::ChangeAsked { by, .. } => format!("{by} asked for a change."),
            Self::Cancelled { by } => format!("{by} cancelled this request."),
            Self::Failed { why } => why.clone(),
            Self::PullRequest { number, .. } => format!("Pull request #{number} is open."),
            Self::Build(text) | Self::Notice(text) => text.clone(),
        }
    }

    pub fn definition_id(&self) -> Option<&str> {
        match self {
            Self::Definition(content) => Some(&content.definition_id),
            _ => None,
        }
    }

    /// What an earlier definition's message says in place of its buttons once
    /// this is posted.
    pub fn closing_line(&self) -> String {
        match self {
            Self::Approved { .. } | Self::Cancelled { .. } => self.notice(),
            Self::Definition(_) => "Replaced by a newer definition.".into(),
            _ => "No longer open for approval.".into(),
        }
    }

    /// The messages that say it, in order. The same content always gives the
    /// same parts, so a part already in the thread is never sent again.
    pub fn messages(&self, post_id: &str) -> Vec<SlackBody> {
        let mut parts: Vec<Vec<Value>> = vec![Vec::new()];
        let mut used = 0;
        for block in self.blocks() {
            let length = size(&block.to_string());
            let part = parts.last().expect("there is always a part");
            if !part.is_empty() && (part.len() >= BLOCKS_MAX || used + length > MESSAGE_MAX) {
                parts.push(Vec::new());
                used = 0;
            }
            used += length;
            parts
                .last_mut()
                .expect("there is always a part")
                .push(block);
        }
        let notice = pieces(&self.notice().replace('\n', " "), NOTICE_MAX)
            .into_iter()
            .next()
            .unwrap_or_else(|| "TermLoop".into());
        let last = parts.len() - 1;
        parts
            .into_iter()
            .enumerate()
            .map(|(part, blocks)| SlackBody {
                text: notice.clone(),
                blocks: Value::Array(blocks),
                mark: Some(PostMark {
                    post_id: post_id.to_owned(),
                    part,
                    definition_id: self
                        .definition_id()
                        .filter(|_| part == last)
                        .map(str::to_owned),
                }),
            })
            .collect()
    }
}

/// A definition's message, as Slack has it, with `line` instead of its
/// buttons. `None` when it has none any more.
pub fn settled(blocks: &Value, mark: &PostMark, line: &str) -> Option<SlackBody> {
    let mut blocks = blocks.as_array()?.clone();
    let buttons = blocks.iter_mut().find(|block| block["type"] == "actions")?;
    let line = pieces(line, NOTICE_MAX * 2).into_iter().next()?;
    *buttons = context(&line);
    Some(SlackBody {
        text: line,
        blocks: Value::Array(blocks),
        mark: Some(mark.clone()),
    })
}
