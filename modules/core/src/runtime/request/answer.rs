//! What the agent answers with: `request_reply` or `request_define`. The
//! daemon takes one that keeps the rules and names what is wrong with any
//! other, so the agent can correct it.

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{
    REQUEST_CORRECTIONS_MAX, REQUEST_CRITERIA_MAX, REQUEST_LINE_MAX_BYTES, REQUEST_QUESTIONS_MAX,
    REQUEST_SECTION_MAX_BYTES, REQUEST_TEXT_MAX_BYTES, REQUEST_TITLE_MAX_CHARS, RequestAnswer,
    RequestAuthor, RequestDefinition, RequestDefinitionState, RequestDelivery, RequestFailure,
    RequestMessage, RequestState, may_not_be_public, valid_request_text,
};

use super::plain_text;
use super::turn::{LEAVING_BOUND_MS, Phase};
use crate::runtime::playbook_fixer::submission::one_line;
use crate::session_launch::AgentMcpRole;
use crate::{CoreError, CoreRuntime};

const DETAIL_MAX_BYTES: usize = 1_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReplyDraft {
    text: String,
    #[serde(default)]
    questions: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DefinitionDraft {
    title: String,
    goal: String,
    acceptance_criteria: Vec<String>,
    out_of_scope: Vec<String>,
    #[serde(default)]
    notes: Option<String>,
}

/// What is wrong with an answer.
enum Wrong {
    /// In a parser's words, which quote the answer: for its author alone.
    Shape(String),
    /// In our own words.
    Rule(String),
}

struct Checked {
    text: String,
    questions: Vec<String>,
    definition: Option<RequestDefinition>,
}

impl CoreRuntime {
    /// Takes the answer of the caller's own turn. The token decides which
    /// turn it is; nothing the caller says is looked at. The people's side
    /// hears of it through the request's posts.
    pub fn answer_request(
        &mut self,
        token: &str,
        tool: &str,
        answer: Value,
        now: u64,
    ) -> Result<Value, CoreError> {
        let (turn_id, request_id) = self.authenticated_request_turn(token)?;
        let checked = match tool {
            "request_reply" => checked_reply(answer),
            "request_define" => checked_definition(answer),
            _ => return Err(CoreError::MethodNotFound),
        };
        let checked = match checked {
            Ok(checked) => checked,
            Err(wrong) => return self.refuse_request_answer(&turn_id, &request_id, wrong, now),
        };
        let mut request = self.known_request(&request_id)?;
        let agent = self
            .requests
            .runs
            .get(&turn_id)
            .and_then(|run| run.agent.as_ref())
            .ok_or(CoreError::CapabilityDenied)?;
        let mut conversation = agent.conversation.clone();
        if let Some(conversation) = &mut conversation
            && let Some(reported) = self.reported_conversation(&agent.session_id)
        {
            conversation.reference = reported;
        }
        let message = RequestMessage {
            id: termloop_platform::generate_opaque_id(),
            author: RequestAuthor::Agent {
                name: self
                    .product_owner()
                    .map_or_else(|| "Product Owner".to_owned(), |(agent, _)| agent.name),
            },
            text: checked.text,
            before_the_request: false,
            questions: checked.questions,
            definition_id: checked
                .definition
                .as_ref()
                .map(|definition| definition.id.clone()),
            sent_at_epoch_ms: now,
            delivery: Some(RequestDelivery::Waiting),
            started_over: agent.started_over,
            message_key: None,
        };
        let mut turn = self.current_request_turn(&request);
        if let Some(turn) = &mut turn {
            turn.answered(&message);
        }
        request.take_answer(
            RequestAnswer {
                message,
                definition: checked.definition,
                given: agent.given,
                conversation,
            },
            termloop_platform::generate_opaque_id(),
            termloop_platform::generate_opaque_id(),
        );
        if let Some(turn) = &mut turn {
            turn.title.clone_from(&request.title);
        }
        self.keep_request_after_turn(request, turn)?;
        if let Some(run) = self.requests.runs.get_mut(&turn_id) {
            run.phase = Phase::Leaving {
                until_epoch_ms: now.saturating_add(LEAVING_BOUND_MS),
            };
        }
        Ok(json!({ "status": "delivered", "correctionsLeft": 0 }))
    }

    fn refuse_request_answer(
        &mut self,
        turn_id: &str,
        request_id: &str,
        wrong: Wrong,
        now: u64,
    ) -> Result<Value, CoreError> {
        let (reason, detail) = match wrong {
            Wrong::Shape(reason) => (
                one_line(&reason, DETAIL_MAX_BYTES),
                "its answer did not have the asked form".to_owned(),
            ),
            Wrong::Rule(reason) => (reason.clone(), reason),
        };
        let mut request = self.known_request(request_id)?;
        let turn = request.turn.as_mut().ok_or(CoreError::CapabilityDenied)?;
        let left = if turn.corrections >= REQUEST_CORRECTIONS_MAX {
            self.end_request_run(turn_id, RequestFailure::NoAnswer, Some(detail), now);
            0
        } else {
            turn.corrections += 1;
            let left = REQUEST_CORRECTIONS_MAX + 1 - turn.corrections;
            self.keep_request(request)?;
            left
        };
        Ok(json!({ "status": "refused", "reason": reason, "correctionsLeft": left }))
    }

    /// The turn and request of this token's own live Session.
    fn authenticated_request_turn(&mut self, token: &str) -> Result<(String, String), CoreError> {
        let principal = self.mcp_authorizer.authenticate(token)?;
        let AgentMcpRole::ProductOwner { turn_id } = principal.role() else {
            return Err(CoreError::CapabilityDenied);
        };
        let is_live = self.store.sessions().iter().any(|session| {
            session.id == principal.session_id()
                && session.runtime_epoch == principal.runtime_epoch()
                && session.lifecycle_state == "running"
        });
        let run = self
            .requests
            .runs
            .get_mut(turn_id)
            .filter(|run| run.phase == Phase::Working && is_live)
            .ok_or(CoreError::CapabilityDenied)?;
        let is_its_turn = self.store.request(&run.request_id).is_some_and(|request| {
            request.state == RequestState::Working
                && request
                    .turn
                    .as_ref()
                    .is_some_and(|turn| turn.id == *turn_id)
        });
        let agent = run
            .agent
            .as_mut()
            .filter(|agent| {
                is_its_turn
                    && agent.session_id == principal.session_id()
                    && agent.runtime_epoch == principal.runtime_epoch()
            })
            .ok_or(CoreError::CapabilityDenied)?;
        agent.started = true;
        Ok((turn_id.clone(), run.request_id.clone()))
    }
}

fn checked_reply(answer: Value) -> Result<Checked, Wrong> {
    let draft: ReplyDraft =
        serde_json::from_value(answer).map_err(|error| Wrong::Shape(error.to_string()))?;
    Ok(Checked {
        text: section("text", &draft.text, REQUEST_TEXT_MAX_BYTES)?,
        questions: lines("questions", draft.questions, 0, REQUEST_QUESTIONS_MAX)?,
        definition: None,
    })
}

fn checked_definition(answer: Value) -> Result<Checked, Wrong> {
    let draft: DefinitionDraft =
        serde_json::from_value(answer).map_err(|error| Wrong::Shape(error.to_string()))?;
    let title = line("title", &draft.title, REQUEST_TITLE_MAX_CHARS * 4)?;
    if title.chars().count() > REQUEST_TITLE_MAX_CHARS {
        return Err(Wrong::Rule(format!(
            "title: write at most {REQUEST_TITLE_MAX_CHARS} characters"
        )));
    }
    let notes = draft
        .notes
        .filter(|notes| !notes.trim().is_empty())
        .map(|notes| section("notes", &notes, REQUEST_SECTION_MAX_BYTES))
        .transpose()?;
    Ok(Checked {
        text: title.clone(),
        questions: Vec::new(),
        definition: Some(RequestDefinition {
            id: termloop_platform::generate_opaque_id(),
            title,
            goal: section("goal", &draft.goal, REQUEST_SECTION_MAX_BYTES)?,
            acceptance_criteria: lines(
                "acceptanceCriteria",
                draft.acceptance_criteria,
                1,
                REQUEST_CRITERIA_MAX,
            )?,
            out_of_scope: lines("outOfScope", draft.out_of_scope, 0, REQUEST_CRITERIA_MAX)?,
            notes,
            state: RequestDefinitionState::Open,
            decided_by: None,
            decided_at_epoch_ms: None,
        }),
    })
}

/// Text of several lines that may be shown to everyone in the channel.
fn section(field: &str, text: &str, max: usize) -> Result<String, Wrong> {
    let text = plain_text(text);
    if !valid_request_text(&text, max) {
        return Err(Wrong::Rule(format!(
            "{field}: write 1 to {max} bytes of plain text"
        )));
    }
    public(field, text)
}

fn line(field: &str, text: &str, max: usize) -> Result<String, Wrong> {
    let line = one_line(text, text.len());
    if line.is_empty() || line.len() > max {
        return Err(Wrong::Rule(format!(
            "{field}: write 1 to {max} bytes on one line"
        )));
    }
    public(field, line)
}

fn lines(field: &str, texts: Vec<String>, min: usize, max: usize) -> Result<Vec<String>, Wrong> {
    if !(min..=max).contains(&texts.len()) {
        return Err(Wrong::Rule(format!("{field}: name {min} to {max}")));
    }
    texts
        .iter()
        .map(|text| line(field, text, REQUEST_LINE_MAX_BYTES))
        .collect()
}

fn public(field: &str, text: String) -> Result<String, Wrong> {
    if may_not_be_public(&text) {
        return Err(Wrong::Rule(format!(
            "{field}: it seems to hold a credential or an e-mail address, which must not be posted"
        )));
    }
    Ok(text)
}
