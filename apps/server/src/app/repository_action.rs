//! The tools of an agent action that works with the repository. Only the
//! agent of such a run sees them; Core checks every call against its run.

use serde_json::{Value, json};
use termloop_core::CoreError;

use super::AppState;

pub(super) fn is_tool(name: &str) -> bool {
    termloop_core::REPOSITORY_ACTION_TOOLS.contains(&name)
}

pub(super) fn tools() -> Vec<Value> {
    let path = json!({
        "type": "string", "description": "From the root of the checkout, such as src/main.ts"
    });
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "name": name,
            "description": description,
            "inputSchema": {
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            },
        })
    };
    vec![
        tool(
            "file_read",
            "Read lines of a text file in your checkout.",
            json!({
                "path": path,
                "offset": { "type": "integer", "minimum": 1, "description": "First line, counted from 1" },
                "limit": { "type": "integer", "minimum": 1, "description": "Lines to read, 400 without it" },
            }),
            &["path"],
        ),
        tool(
            "file_write",
            "Write a whole text file in your checkout.",
            json!({ "path": path, "content": { "type": "string" } }),
            &["path", "content"],
        ),
        tool(
            "file_edit",
            "Replace one text in a file of your checkout. It has to be there exactly once.",
            json!({
                "path": path,
                "oldText": { "type": "string" },
                "newText": { "type": "string" },
            }),
            &["path", "oldText", "newText"],
        ),
        tool(
            "git",
            "Run one Git command in your checkout: log, show, diff, status, fetch, branch, switch, checkout, cherry-pick, add, rm or commit. It never pushes. exitCode is not 0 when Git refused or met a conflict.",
            json!({
                "arguments": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1,
                    "description": "Without git itself, such as [\"log\", \"--oneline\", \"-5\", \"origin/main\"]",
                },
            }),
            &["arguments"],
        ),
        tool(
            "push_branch",
            "Push the current commit to GitHub as a new branch. Returns the branch's full name.",
            json!({
                "name": { "type": "string", "description": "A few words for its name, such as pick-7-to-main" },
            }),
            &["name"],
        ),
        tool(
            "github",
            "Send one request about this repository to GitHub's REST API. The answer has its status and body.",
            json!({
                "method": { "type": "string", "enum": ["GET", "POST", "PATCH"] },
                "path": { "type": "string", "description": "Below the repository, such as /pulls/7/reviews" },
                "body": { "type": "object", "description": "The JSON body of a POST or PATCH" },
            }),
            &["method", "path"],
        ),
    ]
}

/// The inner error is what the call was refused for, in plain words.
pub(super) async fn call(
    token: &str,
    name: &str,
    arguments: Value,
    state: &AppState,
) -> Result<Result<Value, String>, CoreError> {
    let call = state.core.lock().await.plan_repository_tool(
        token,
        name,
        arguments,
        termloop_platform::current_epoch_ms(),
    )?;
    let state = state.clone();
    // Its own task: what it does on GitHub is recorded when the caller leaves.
    tokio::spawn(async move {
        let unanswered = call.unanswered();
        let outcome = tokio::task::spawn_blocking(move || call.execute())
            .await
            .unwrap_or(unanswered);
        let changed = state.core.lock().await.settle_repository_tool(&outcome);
        if changed {
            super::playbook_fixer::invalidate(&state).await;
        }
        outcome.answer
    })
    .await
    .map_err(|_| CoreError::Terminal("the repository tool stopped".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_becomes_of_a_run_can_be_shown() {
        for reason in ["repositoryUnavailable", "githubNotConnected"] {
            let row = json!({
                "taskId": "task", "milestoneId": "step", "milestoneTitle": "Reached main",
                "id": "run", "name": "Pick", "kind": "agent", "answer": "yes",
                "headCommit": "a".repeat(40), "state": "failed", "reason": reason,
                "createdAtEpochMs": 1,
                "pullRequests": [
                    { "number": 12, "url": "https://github.com/acme/widgets/pull/12" }
                ],
            });
            serde_json::from_value::<termloop_contract::current::PlaybookActionRunDto>(row)
                .unwrap();
        }
    }
}
