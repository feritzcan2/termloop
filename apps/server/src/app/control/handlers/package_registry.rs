//! `packageRegistry.*`: the passwords of private package registries. A closed
//! connection does not stop a change between the registry's answer and the
//! stored password.

use serde_json::Value;
use termloop_core::CoreError;
use termloop_core::package_registries::RegistryPasswordChange;

use super::super::super::{AppState, slack::publish_status};

pub(in crate::app::control) async fn package_registry(
    method: &str,
    params: Value,
    state: &AppState,
) -> Result<Value, CoreError> {
    if method == "packageRegistry.list" {
        return Ok(state.core.lock().await.package_registry_status());
    }
    let (method, state) = (method.to_owned(), state.clone());
    let changing = state.clone();
    match tokio::spawn(async move { change(&method, params, &changing).await }).await {
        Ok(answer) => answer,
        Err(_) => state
            .core
            .lock()
            .await
            .registry_password_changed(RegistryPasswordChange::lost()),
    }
}

async fn change(method: &str, params: Value, state: &AppState) -> Result<Value, CoreError> {
    // Each plan is made in its own statement: the lock ends with it.
    let changed = match method {
        "packageRegistry.give" | "packageRegistry.replace" => {
            let replaces = method == "packageRegistry.replace";
            let planned = state
                .core
                .lock()
                .await
                .plan_registry_password(params, replaces)?;
            match planned {
                Ok(give) => give.execute().await,
                Err(refused) => refused,
            }
        }
        "packageRegistry.remove" => {
            let planned = state
                .core
                .lock()
                .await
                .plan_registry_password_removal(&params)?;
            match planned {
                Ok(remove) => remove.execute().await,
                Err(refused) => refused,
            }
        }
        _ => return Err(CoreError::MethodNotFound),
    };
    let answer = state.core.lock().await.registry_password_changed(changed)?;
    state.environment_setup_wake.notify_one();
    publish_status(state);
    Ok(answer)
}

#[cfg(test)]
mod tests;
