//! The Checks a Project's Playbook steps can copy: the built-in ones and the
//! Project's own. Picking one is the client's work: it writes the content
//! into the step, which is judged by that copy alone.

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{
    PLAYBOOK_CHECK_QUESTION_MAX_BYTES, PLAYBOOK_CHECKS_MAX, PlaybookCheck, PlaybookCheckContent,
    PlaybookDeterministicCheck, PlaybookDeterministicCheckKind,
};

use super::playbook_templates::PR_REVIEW_CRITERIA;
use crate::{CoreError, CoreRuntime, error::display_name, required_string, store_error};

const TESTS_COVER_CRITERIA: &str = "Automated tests cover the behaviour this pull request adds or changes, its error paths included, and a bug it fixes has a test that fails without the fix. A change that needs no test, such as documentation, comments, or configuration without logic, counts as covered. Name the untested behaviour and its file.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum CheckKind {
    Agent,
    Deterministic,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CheckDraft {
    project_id: String,
    #[serde(default)]
    id: Option<String>,
    name: String,
    kind: CheckKind,
    #[serde(default)]
    question: Option<String>,
    #[serde(default)]
    deterministic_check: Option<PlaybookDeterministicCheck>,
    expected_revision: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CheckDelete {
    project_id: String,
    id: String,
    expected_revision: u64,
}

/// Each maps to something TermLoop already does: the review a new Project's
/// first step asks for, the question missing tests are written after, and two
/// of its own pull request reads.
pub(crate) fn built_in_checks() -> [PlaybookCheck; 4] {
    let reads = |id: &str, name: &str, kind| PlaybookCheck {
        id: id.to_owned(),
        name: name.to_owned(),
        content: PlaybookCheckContent::Deterministic {
            deterministic_check: PlaybookDeterministicCheck {
                kind,
                base_branch: None,
            },
        },
    };
    [
        PlaybookCheck {
            id: "pr-review".to_owned(),
            name: "PR review".to_owned(),
            content: PlaybookCheckContent::Agent {
                question: PR_REVIEW_CRITERIA.to_owned(),
            },
        },
        PlaybookCheck {
            id: "tests-cover-the-change".to_owned(),
            name: "Tests cover the change?".to_owned(),
            content: PlaybookCheckContent::Agent {
                question: TESTS_COVER_CRITERIA.to_owned(),
            },
        },
        reads(
            "pr-merged",
            "PR is merged",
            PlaybookDeterministicCheckKind::PullRequestMerged,
        ),
        reads(
            "ci-green",
            "CI is green",
            PlaybookDeterministicCheckKind::PullRequestChecksPassing,
        ),
    ]
}

fn projection(check: &PlaybookCheck, built_in: bool) -> Value {
    let mut value = json!(check);
    value["builtIn"] = json!(built_in);
    value
}

impl CoreRuntime {
    pub(crate) fn list_playbook_checks(&self, params: Value) -> Result<Value, CoreError> {
        let project_id = required_string(&params, "projectId")?;
        if !self.project_exists(&project_id) {
            return Err(CoreError::NotFound);
        }
        let library = self.store.playbook_checks(&project_id);
        let own = library.map_or(&[][..], |library| &library.checks);
        Ok(json!({
            "revision": library.map_or(0, |library| library.revision),
            "checks": built_in_checks()
                .iter()
                .map(|check| projection(check, true))
                .chain(own.iter().map(|check| projection(check, false)))
                .collect::<Vec<_>>(),
        }))
    }

    pub(crate) fn save_playbook_check(&mut self, params: Value) -> Result<Value, CoreError> {
        let draft: CheckDraft =
            serde_json::from_value(params).map_err(|_| CoreError::InvalidParams("check".into()))?;
        if !self.project_exists(&draft.project_id) {
            return Err(CoreError::NotFound);
        }
        let built_in = built_in_checks();
        let library = self.store.playbook_checks(&draft.project_id);
        let own = library.map_or(&[][..], |library| &library.checks);
        if library.map_or(0, |library| library.revision) != draft.expected_revision {
            return Err(CoreError::RevisionConflict);
        }
        match &draft.id {
            Some(id) => refuse_built_in(&built_in, id, "changed")?,
            None if own.len() + library.map_or(0, |library| library.jobs.len())
                >= PLAYBOOK_CHECKS_MAX =>
            {
                return Err(CoreError::InvalidParams(format!(
                    "a Project has at most {PLAYBOOK_CHECKS_MAX} Checks; delete one first"
                )));
            }
            None => {}
        }
        if let Some(id) = &draft.id
            && !own.iter().any(|check| check.id == *id)
        {
            return Err(CoreError::NotFound);
        }
        let check = PlaybookCheck {
            name: display_name("name", &draft.name)?.trim().to_owned(),
            content: content(draft.kind, draft.question, draft.deterministic_check)?,
            id: draft
                .id
                .unwrap_or_else(|| format!("check-{}", termloop_platform::generate_opaque_id())),
        };
        if !check.is_valid() {
            return Err(CoreError::InvalidParams(
                "check: its name must be 1 to 80 characters and its question plain text".into(),
            ));
        }
        if let Some(other) = built_in.iter().chain(own).find(|other| {
            other.id != check.id && other.name.to_lowercase() == check.name.to_lowercase()
        }) {
            return Err(CoreError::InvalidParams(format!(
                "name: another Check is already named \"{}\"",
                other.name
            )));
        }
        let revision = self
            .store
            .save_playbook_check(
                &self.write_authority,
                &draft.project_id,
                check.clone(),
                draft.expected_revision,
            )
            .map_err(store_error)?;
        Ok(json!({ "revision": revision, "check": projection(&check, false) }))
    }

    /// Steps that copied the Check keep their copy, so nothing blocks this.
    pub(crate) fn delete_playbook_check(&mut self, params: Value) -> Result<Value, CoreError> {
        let params: CheckDelete =
            serde_json::from_value(params).map_err(|_| CoreError::InvalidParams("check".into()))?;
        refuse_built_in(&built_in_checks(), &params.id, "deleted")?;
        let revision = self
            .store
            .delete_playbook_check(
                &self.write_authority,
                &params.project_id,
                &params.id,
                params.expected_revision,
            )
            .map_err(store_error)?;
        Ok(json!({ "revision": revision }))
    }
}

fn refuse_built_in(built_in: &[PlaybookCheck], id: &str, what: &str) -> Result<(), CoreError> {
    match built_in.iter().find(|check| check.id == id) {
        Some(check) => Err(CoreError::InvalidParams(format!(
            "\"{}\" is a built-in Check: it cannot be {what}",
            check.name
        ))),
        None => Ok(()),
    }
}

/// The content its kind takes, and nothing of the other kind.
fn content(
    kind: CheckKind,
    question: Option<String>,
    deterministic_check: Option<PlaybookDeterministicCheck>,
) -> Result<PlaybookCheckContent, CoreError> {
    match (kind, question, deterministic_check) {
        (CheckKind::Agent, Some(question), None) => {
            let question = question.replace("\r\n", "\n").trim().to_owned();
            if question.is_empty() || question.len() > PLAYBOOK_CHECK_QUESTION_MAX_BYTES {
                return Err(CoreError::InvalidParams(format!(
                    "question: write 1 to {PLAYBOOK_CHECK_QUESTION_MAX_BYTES} bytes"
                )));
            }
            Ok(PlaybookCheckContent::Agent { question })
        }
        (CheckKind::Deterministic, None, Some(deterministic_check)) => {
            if !deterministic_check.is_valid() {
                return Err(CoreError::InvalidParams(
                    "deterministicCheck: check its baseBranch".into(),
                ));
            }
            Ok(PlaybookCheckContent::Deterministic {
                deterministic_check,
            })
        }
        _ => Err(CoreError::InvalidParams(
            "check: an agent Check has a question, a deterministic one a deterministicCheck".into(),
        )),
    }
}

#[cfg(test)]
#[path = "playbook_checks/tests.rs"]
mod tests;
