//! Checking the two keys with Slack, storing them, and deleting them.

use serde_json::Value;
use termloop_domain::SlackLinks;
use termloop_providers::slack::{
    REQUIRED_SCOPES, SlackFailure, SlackIdentity, SlackKeys, SlackKeysMalformed, SlackStored,
    SlackWorkspace,
};

use super::{SlackConnection, SlackKeyStore, SlackRefusal, refuse, while_connected};
use crate::{CoreError, CoreRuntime, store_error};

pub struct SlackConnect {
    connection: SlackConnection,
    store: SlackKeyStore,
    keys: SlackKeys,
}

pub struct SlackDisconnect {
    connection: SlackConnection,
    store: SlackKeyStore,
}

/// Takes the key out of `params`, so that no copy outlives its plan.
fn key_param(params: &mut Value, name: &str) -> Result<zeroize::Zeroizing<Vec<u8>>, CoreError> {
    match params.get_mut(name).map(Value::take) {
        Some(Value::String(key)) => Ok(zeroize::Zeroizing::new(key.into_bytes())),
        _ => Err(CoreError::InvalidParams(name.into())),
    }
}

/// The scopes the bot needs and does not have; none when Slack did not say.
pub fn missing_scopes(identity: &SlackIdentity) -> Vec<String> {
    let Some(scopes) = &identity.scopes else {
        return Vec::new();
    };
    REQUIRED_SCOPES
        .iter()
        .filter(|needed| !scopes.iter().any(|scope| scope == *needed))
        .map(|needed| (*needed).to_owned())
        .collect()
}

impl CoreRuntime {
    fn slack_store(&self) -> Result<SlackKeyStore, CoreError> {
        self.slack
            .store()
            .ok_or_else(|| refuse(SlackRefusal::Unavailable))
    }

    /// `params` is consumed: the keys in it are wiped with the plan.
    pub fn plan_slack_connect(&self, mut params: Value) -> Result<SlackConnect, CoreError> {
        let bot = key_param(&mut params, "botToken")?;
        let app = key_param(&mut params, "appToken")?;
        let keys = SlackKeys::new(&bot, &app).map_err(|malformed| {
            refuse(match malformed {
                SlackKeysMalformed::BotToken => SlackRefusal::BotTokenMalformed,
                SlackKeysMalformed::AppToken => SlackRefusal::AppTokenMalformed,
            })
        })?;
        Ok(SlackConnect {
            connection: self.slack.clone(),
            store: self.slack_store()?,
            keys,
        })
    }

    pub fn plan_slack_disconnect(&self) -> Result<SlackDisconnect, CoreError> {
        Ok(SlackDisconnect {
            connection: self.slack.clone(),
            store: self.slack_store()?,
        })
    }

    /// Drops the links of another workspace than the connected one: they
    /// must not come back to life. They count for nothing before that either.
    pub fn forget_foreign_slack_links(&mut self) -> Result<(), CoreError> {
        let Some(session) = self.slack.session() else {
            return Ok(());
        };
        if self.store.slack_links().is_empty() || !self.slack_links_of(&session).is_empty() {
            return Ok(());
        }
        self.store
            .record_slack_links(&self.write_authority, SlackLinks::default())
            .map(|_| ())
            .map_err(store_error)
    }
}

impl SlackConnect {
    /// Asks Slack, only reading, and writes the private document. Never call
    /// under the core lock. Nothing is stored unless every check passes.
    pub async fn execute(self) -> Result<(), CoreError> {
        let workspace = self.check().await.map_err(refuse)?;
        let _one = self.connection.shared.changing.lock().await;
        let stored = SlackStored {
            keys: self.keys,
            workspace,
        };
        let store = self.store;
        let kept = stored.clone();
        tokio::task::spawn_blocking(move || store.save(&kept))
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| refuse(SlackRefusal::StorageFailed))?;
        self.connection.replace(Some(stored), false);
        Ok(())
    }

    async fn check(&self) -> Result<SlackWorkspace, SlackRefusal> {
        let api = &self.connection.api;
        let identity = api
            .identity(&self.keys)
            .await
            .map_err(|failure| match failure {
                SlackFailure::Refused => SlackRefusal::NotOneWorkspace,
                other => while_connected(other),
            })?;
        let missing = missing_scopes(&identity);
        if !missing.is_empty() {
            return Err(SlackRefusal::ScopesMissing(missing));
        }
        // The address it answers is good for one connection; unused, it
        // expires.
        api.socket_url(&self.keys)
            .await
            .map_err(|failure| match failure {
                SlackFailure::Rejected => SlackRefusal::AppTokenRejected,
                SlackFailure::ScopeMissing(_) => SlackRefusal::AppScopeMissing,
                SlackFailure::Refused => SlackRefusal::SocketModeOff,
                other => while_connected(other),
            })?;
        // Without both names there is nothing to compare.
        if let Some(app) = self.keys.app_of_app_key()
            && let Ok(Some(of_bot)) = api.app_of_bot(&self.keys, &identity.bot_id).await
            && of_bot != app
        {
            return Err(SlackRefusal::DifferentApps);
        }
        Ok(SlackWorkspace {
            id: identity.workspace_id,
            name: identity.workspace_name,
            bot_user_id: identity.bot_user_id,
            bot_name: identity.bot_name,
            connected_at_epoch_ms: termloop_platform::current_epoch_ms(),
        })
    }
}

impl SlackDisconnect {
    /// The keys stay in use when they could not be deleted: a restart would
    /// bring them back.
    pub async fn execute(self) -> Result<(), CoreError> {
        let _one = self.connection.shared.changing.lock().await;
        let store = self.store;
        tokio::task::spawn_blocking(move || store.remove())
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| refuse(SlackRefusal::RemoveFailed))?;
        self.connection.replace(None, false);
        Ok(())
    }
}
