//! `slack.*`: the company's Slack App and the channels linked to Projects.
//! Slack is asked outside the core lock, and a closed connection does not
//! stop that between Slack's answer and the stored keys.

use serde_json::{Value, json};
use termloop_core::CoreError;
use termloop_core::slack::SlackRefusal;

use super::super::super::{AppState, current_epoch_ms, slack};

pub(in crate::app::control) async fn slack(
    method: &str,
    params: Value,
    state: &AppState,
) -> Result<Value, CoreError> {
    if method == "slack.status" {
        return Ok(state.core.lock().await.slack_status());
    }
    let (method, state) = (method.to_owned(), state.clone());
    tokio::spawn(async move { change(&method, params, &state).await })
        .await
        .map_err(|_| CoreError::SlackRefused(SlackRefusal::Unavailable))?
}

async fn change(method: &str, params: Value, state: &AppState) -> Result<Value, CoreError> {
    // Each plan is made in its own statement: the lock ends with it.
    match method {
        "slack.connect" => {
            let connect = state.core.lock().await.plan_slack_connect(params)?;
            connect.execute().await?;
            state.core.lock().await.forget_foreign_slack_links()?;
        }
        "slack.disconnect" => {
            let disconnect = state.core.lock().await.plan_slack_disconnect()?;
            disconnect.execute().await?;
        }
        "slack.channels" => {
            let list = state.core.lock().await.plan_slack_channels(&params)?;
            return list.execute().await;
        }
        "slack.people" => {
            let list = state.core.lock().await.plan_slack_people(&params)?;
            return list.execute().await;
        }
        "slack.linkPut" => {
            let check = state.core.lock().await.plan_slack_link(&params)?;
            let checked = check.execute().await?;
            state
                .core
                .lock()
                .await
                .put_slack_link(checked, current_epoch_ms())?;
        }
        "slack.linkRemove" => state.core.lock().await.remove_slack_link(&params)?,
        _ => return Err(CoreError::MethodNotFound),
    }
    let status = state.core.lock().await.slack_status();
    slack::publish_status(state);
    Ok(json!({ "status": status }))
}
